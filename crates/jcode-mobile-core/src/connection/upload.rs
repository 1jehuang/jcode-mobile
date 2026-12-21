//! A direct turn is a notification on the SDK, but a POST on the wire. Until
//! the server opens that turn's stream there is no inbox for follow-ups.
use super::{ConnectionOutput, InterruptSend, InterruptSends, Request, Sender, SessionImage};

pub type VideoSheet = fn(&SessionImage) -> Option<Vec<u8>>;
pub const VIDEO_SHEET_MAX_BYTES: usize = 1536 * 1024;
pub const VIDEO_PREVIEW_FAILED: &str =
    "Couldn't read frames from this video. Try a different clip or attach a photo.";
pub(crate) const UPLOAD_ENDED: &str = "The upload ended before this follow-up could be sent.";

/// A direct mobile turn has no reverse worker for video reads. Only transform
/// the transport's copy, before base64 encoding. Never send a text-only subset
/// or upload the original (including audio) if the device can't decode it.
pub(super) fn prepare(request: &mut Request, sheet: VideoSheet) -> Result<(), &'static str> {
    let images = match request {
        Request::MessageWithImages { images, .. }
        | Request::SoftInterruptWithImages { images, .. } => images,
        _ => return Ok(()),
    };
    for clip in images.iter_mut().filter(|item| item.is_video()) {
        clip.validate_attachment()
            .map_err(|_| VIDEO_PREVIEW_FAILED)?;
        let jpeg = sheet(clip)
            .filter(|data| {
                data.len() <= VIDEO_SHEET_MAX_BYTES
                    && data.starts_with(&[0xff, 0xd8, 0xff])
                    && data.ends_with(&[0xff, 0xd9])
            })
            .ok_or(VIDEO_PREVIEW_FAILED)?;
        *clip = SessionImage::new("image/jpeg", jpeg);
    }
    Ok(())
}

/// Owned by one attachment to one session. While waiting, follow-ups retain
/// their original take-back tickets. Stop and other controls never wait here.
#[derive(Default)]
pub(super) struct Pending(Option<Vec<Request>>);

impl Pending {
    pub(super) fn dispatch(&mut self, request: Request, tx: &Sender<Request>) -> Result<(), ()> {
        if let Some(waiting) = &mut self.0
            && request.interrupt_id().is_some()
        {
            waiting.push(request);
            return Ok(());
        }
        if matches!(request, Request::MessageWithImages { .. }) {
            self.0.get_or_insert_default();
        }
        tx.send(request).map_err(|_| ())
    }

    pub(super) fn accept(&mut self, tx: &Sender<Request>) -> Result<(), ()> {
        for request in self.0.take().unwrap_or_default() {
            // The ordered worker checks the ticket again on handoff.
            tx.send(request).map_err(|_| ())?;
        }
        Ok(())
    }

    pub(super) fn reject(
        &mut self,
        sid: &str,
        sends: &InterruptSends,
        emit: &dyn Fn(ConnectionOutput),
    ) {
        for request in self.0.take().unwrap_or_default() {
            if let Some(client_id) = request.interrupt_id()
                && sends.lock().unwrap().remove(&client_id) == Some(InterruptSend::Waiting)
            {
                emit(ConnectionOutput::FollowUpNotSent {
                    session_id: sid.into(),
                    client_id,
                    message: UPLOAD_ENDED,
                });
            }
        }
    }
}
