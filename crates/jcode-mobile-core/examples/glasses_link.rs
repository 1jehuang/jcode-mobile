//! Stdio driver for the in-memory Bluetooth/QEMU lab. In fixture mode there
//! is no account or network access. Only explicit --watch can start a Cloud
//! attachment, and then fixture events and microphone input are disabled.
use jcode_mobile_core::{
    AccountStore, ApiEvent, Config, Connection, ConnectionOutput, ConnectionPhase,
    glasses::{Action, CONTROL, EVENTS, Glasses, SERVICE},
};
use serde::Deserialize;
use serde_json::json;
use std::{
    env,
    io::{self, BufRead, Write},
    num::NonZeroU16,
    sync::mpsc::{Receiver, TryRecvError},
    time::Instant,
};

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
enum Step {
    Fixture { event: Box<ApiEvent> },
    Poll,
    Ack { accepted: bool },
    Notify { value: Vec<u8> },
    Close,
}

fn sample_cloud(
    glasses: &mut Glasses,
    stream: &Receiver<ConnectionOutput>,
) -> Result<(), &'static str> {
    for _ in 0..256 {
        let output = match stream.try_recv() {
            Ok(output) => output,
            Err(TryRecvError::Empty) => break,
            // Never ping a stale page if the worker exited without a phase event.
            Err(TryRecvError::Disconnected) => {
                glasses.close();
                break;
            }
        };
        if matches!(
            output,
            ConnectionOutput::Phase(ConnectionPhase::Failed { .. })
        ) {
            return Err("could not attach to the selected Cloud session");
        }
        glasses.observe(&output);
    }
    Ok(())
}

fn main() -> Result<(), &'static str> {
    let args: Vec<_> = env::args().skip(1).collect();
    let (mtu, session) = match args.as_slice() {
        [mode, mtu] if mode == "--fixture" => (mtu, None),
        [mode, mtu, id] if mode == "--watch" && !id.trim().is_empty() => (mtu, Some(id.clone())),
        _ => return Err("usage: glasses_link --fixture MTU | --watch MTU CLOUD_SESSION_ID"),
    };
    let tag = if session.is_some() {
        rand::random::<u16>().max(1)
    } else {
        0x1234
    };
    let mut glasses = Glasses::new(
        session.clone().unwrap_or_else(|| "demo".to_owned()),
        NonZeroU16::new(tag).unwrap(),
        mtu.parse().map_err(|_| "invalid MTU")?,
        session.is_none(),
    )
    .ok_or("invalid session or MTU")?;
    let watch = if let Some(id) = session {
        let account = AccountStore::default_location()
            .load()
            .ok_or("sign in to Jcode Mobile first")?;
        let mut config = Config::cloud(account);
        config.max_reconnect_attempts = Some(0);
        Some(Connection::start_with_channel(config, Some(id)))
    } else {
        None
    };
    let start = Instant::now();
    println!("{}", json!({"profile":[SERVICE, CONTROL, EVENTS]}));
    for line in io::stdin().lock().lines() {
        let step: Step = serde_json::from_str(&line.map_err(|_| "input closed")?)
            .map_err(|_| "invalid lab command")?;
        // Only the poll clock samples cloud events. Let every outstanding write
        // finish before applying a new burst, even if deltas arrive continuously.
        if let Some((_, stream)) = &watch
            && matches!(step, Step::Poll)
        {
            sample_cloud(&mut glasses, stream)?;
        }
        let mut action = None;
        let mut samples = 0;
        match step {
            Step::Fixture { event } if watch.is_none() => {
                if *event == ApiEvent::Unknown {
                    return Err("unknown fixture event");
                }
                glasses.observe(&ConnectionOutput::Event(*event));
            }
            Step::Fixture { .. } => return Err("no fixture input on Cloud connections"),
            Step::Ack { accepted } => glasses.write_complete(accepted),
            Step::Notify { value } => {
                action = Some(
                    match glasses
                        .notification(start.elapsed(), &value)
                        .map_err(|_| "notification rejected, disconnect")?
                    {
                        Action::Tap => "tap",
                        Action::Previous => "previous",
                        Action::Next => "next",
                        Action::VoiceStart => "start",
                        Action::Audio(pcm) => {
                            samples = pcm.len() / 2;
                            "audio"
                        }
                        Action::VoiceEnd => "end",
                        Action::VoiceCancel => "cancel",
                    },
                );
            }
            Step::Close => glasses.close(),
            Step::Poll => {}
        }
        let write = glasses.poll_write(start.elapsed());
        println!(
            "{}",
            json!({"write":write, "action":action, "samples":samples, "closed":glasses.closed()})
        );
        io::stdout().flush().map_err(|_| "lab closed")?;
        if glasses.closed() {
            break;
        }
    }
    if let Some((connection, _)) = watch {
        connection.stop();
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;
    use std::time::Duration;

    #[test]
    fn cloud_burst_coalesces_and_a_dead_stream_clears_both_lenses() {
        let mut client = Glasses::new("s".into(), NonZeroU16::MIN, 23, false).unwrap();
        let (tx, rx) = mpsc::channel();
        for value in [
            json!({"ev":"runtime_info", "session_id":"s", "provider":"serverless", "routes":[]}),
            json!({"ev":"text_delta", "session_id":"s", "text":"ok"}),
        ] {
            tx.send(ConnectionOutput::Event(
                serde_json::from_value(value).unwrap(),
            ))
            .unwrap();
        }
        sample_cloud(&mut client, &rx).unwrap();
        assert_eq!(client.poll_write(Duration::ZERO).unwrap()[1], 1);
        client.write_complete(true);
        assert_eq!(&client.poll_write(Duration::ZERO).unwrap()[8..], b"OK");
        client.write_complete(true);
        drop(tx);
        sample_cloud(&mut client, &rx).unwrap();
        assert_eq!(client.poll_write(Duration::ZERO).unwrap()[1], 3);
        client.write_complete(true);
        assert!(client.closed());
    }
}
