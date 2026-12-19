use super::*;
use crate::ApiEvent;
use serde_json::json;

const T: Duration = Duration::ZERO;
const OPEN: [u8; 10] = [1, 1, 0x34, 0x12, 0, 0, 0, 0, 20, 0];
const TAP: [u8; 8] = [1, 0x20, 0x34, 0x12, 1, 0, 0, 0];

fn runtime(session: &str, provider: &str) -> ConnectionOutput {
    ConnectionOutput::Event(
        serde_json::from_value(json!({
            "ev":"runtime_info", "session_id":session, "provider":provider, "routes":[]
        }))
        .unwrap(),
    )
}

fn delta(text: &str) -> ConnectionOutput {
    ConnectionOutput::Event(ApiEvent::TextDelta {
        session_id: "s".into(),
        text: text.into(),
        message_id: None,
    })
}

fn client(mtu: u16, voice: bool) -> Glasses {
    Glasses::new("s".into(), NonZeroU16::new(0x1234).unwrap(), mtu, voice).unwrap()
}

fn online(voice: bool) -> Glasses {
    let mut g = client(23, voice);
    g.observe(&runtime("s", "serverless"));
    let mut expected = OPEN;
    expected[9] = u8::from(voice);
    assert_eq!(g.poll_write(T).unwrap(), expected);
    g.write_complete(true);
    g
}

#[test]
fn idle_until_verified_then_coalesce_and_clear_on_provider_change() {
    let mut g = client(23, false);
    for output in [
        runtime("other", "serverless"),
        runtime("s", "local"),
        delta("private"),
    ] {
        g.observe(&output);
        assert_eq!(g.poll_write(T), None);
    }
    g.observe(&runtime("s", "serverless"));
    assert_eq!(g.poll_write(T).unwrap(), OPEN);
    g.observe(&delta("o"));
    assert_eq!(g.poll_write(T), None);
    g.observe(&delta("k"));
    g.write_complete(true);
    assert_eq!(
        g.poll_write(T).unwrap(),
        [1, 0x10, 0x34, 0x12, 1, 0, 0, 0, b'O', b'K']
    );
    g.observe(&runtime("s", "local"));
    g.observe(&delta("never send"));
    g.write_complete(true);
    assert_eq!(g.poll_write(T).unwrap(), [1, 3, 0x34, 0x12, 2, 0, 0, 0]);
    g.write_complete(true);
    assert!(g.closed());
    assert_eq!(g.poll_write(T), None);
}

#[test]
fn keepalives_do_not_repeat_text_and_failed_writes_do_not_retry() {
    let mut g = online(false);
    assert_eq!(g.poll_write(KEEPALIVE - Duration::from_millis(1)), None);
    assert_eq!(
        g.poll_write(KEEPALIVE).unwrap(),
        [1, 2, 0x34, 0x12, 1, 0, 0, 0]
    );
    assert_eq!(g.poll_write(2 * KEEPALIVE), None);
    g.write_complete(false);
    assert!(g.closed());
    assert_eq!(g.poll_write(2 * KEEPALIVE), None);
    let mut g = online(false);
    g.observe(&delta("should expire"));
    assert_eq!(g.poll_write(EXPIRY), None);
    assert!(g.closed());
}

#[test]
fn tap_hides_without_sending_a_second_copy_and_duplicates_close() {
    let mut g = online(false);
    g.observe(&delta("message"));
    assert_eq!(&g.poll_write(T).unwrap()[8..], b"MESSAGE");
    g.write_complete(true);
    assert!(matches!(g.notification(T, &TAP), Ok(Action::Tap)));
    assert_eq!(g.poll_write(T).unwrap(), [1, 0x13, 0x34, 0x12, 2, 0, 0, 0]);
    g.write_complete(true);
    assert_eq!(g.notification(T, &TAP).err(), Some(LinkError::Sequence));
    assert!(g.closed());
}

#[test]
fn enforce_negotiated_budget_and_uplink_framing() {
    let tag = NonZeroU16::new(1).unwrap();
    assert!(Glasses::new("s".into(), tag, 22, false).is_none());
    assert!(Glasses::new("".into(), tag, 23, false).is_none());
    for (mtu, budget, width) in [(23, 20, 12), (34, 31, 23), (35, 32, 24), (517, 244, 24)] {
        let mut g = client(mtu, false);
        g.observe(&runtime("s", "serverless"));
        assert_eq!(g.poll_write(T).unwrap()[8], budget);
        g.write_complete(true);
        g.observe(&delta(&"a".repeat(width)));
        assert_eq!(g.poll_write(T).unwrap().len(), HEADER + width);
    }
    for bad in [
        &TAP[..7],
        &[2, 32, 52, 18, 1, 0, 0, 0],
        &[1, 32, 52, 0, 1, 0, 0, 0],
        &[1, 32, 52, 18, 1, 0, 0, 0, 1],
        &[1; 21],
    ] {
        let mut g = online(false);
        assert!(g.notification(T, bad).is_err());
        assert!(g.closed());
    }
}

#[test]
fn voice_requires_consent_and_aborts_on_missing_audio() {
    let start = [1, 0x23, 52, 18, 1, 0, 0, 0];
    let pcm = [1, 0x26, 52, 18, 2, 0, 0, 0, 1, 2];
    let end = [1, 0x24, 52, 18, 4, 0, 0, 0];
    assert_eq!(
        online(false).notification(T, &start).err(),
        Some(LinkError::Voice)
    );
    let mut g = online(true);
    assert!(matches!(g.notification(T, &start), Ok(Action::VoiceStart)));
    assert!(matches!(g.notification(T, &pcm), Ok(Action::Audio([1, 2]))));
    assert_eq!(g.notification(T, &end).err(), Some(LinkError::Sequence));
    assert!(g.closed());
    let mut g = online(true);
    assert!(g.notification(T, &start).is_ok());
    assert_eq!(g.notification(T, &pcm[..9]).err(), Some(LinkError::Voice));
}
