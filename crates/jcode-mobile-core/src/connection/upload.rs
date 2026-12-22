//! A direct turn is a notification on the SDK, but a POST on the wire. Until
//! the server opens that turn's stream there is no inbox for follow-ups.
use super::{ConnectionOutput, InterruptSend, InterruptSends, Request, Sender, SessionImage};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

pub type VideoSheet = fn(&SessionImage) -> Option<Vec<u8>>;
pub const VIDEO_SHEET_MAX_BYTES: usize = 1536 * 1024;
pub const VIDEO_PREVIEW_FAILED: &str =
    "Couldn't read frames from this video. Try a different clip or attach a photo.";
pub(crate) const UPLOAD_ENDED: &str = "The turn ended before this follow-up could be sent.";
pub(crate) const UPLOAD_STOPPED: &str = "Upload stopped before sending.";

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

/// Only the worker or Stop can claim the initiating upload. Once the worker
/// wins, Stop must use the normal SDK path, never promise a local cancellation.
#[derive(Clone)]
pub(super) struct Ticket(Arc<AtomicBool>);

impl Ticket {
    pub(super) fn claim(&self) -> bool {
        self.0.swap(false, Ordering::AcqRel)
    }
}

pub(super) type Command = (Request, Option<Ticket>);

/// Owned by one attachment to one session. While waiting, follow-ups retain
/// their original take-back tickets. Stop and other controls never wait here.
#[derive(Default)]
pub(super) struct Pending {
    uploading: Option<Ticket>,
    // Even a text-only turn needs a gateway inbox. Only media has a
    // cancellable local decode, so its ticket cannot double as this gate.
    waiting: Option<Vec<Request>>,
}

impl Pending {
    pub(super) fn stop_before_send(&self) -> bool {
        self.uploading.as_ref().is_some_and(Ticket::claim)
    }

    pub(super) fn dispatch(&mut self, request: Request, tx: &Sender<Command>) -> Result<(), ()> {
        if let Some(waiting) = &mut self.waiting
            && request.interrupt_id().is_some()
        {
            waiting.push(request);
            return Ok(());
        }
        if matches!(
            request,
            Request::Message { .. } | Request::MessageWithImages { .. }
        ) {
            self.waiting.get_or_insert_default();
        }
        let ticket = if matches!(request, Request::MessageWithImages { .. }) {
            let ticket = Ticket(Arc::new(AtomicBool::new(true)));
            self.uploading = Some(ticket.clone());
            Some(ticket)
        } else {
            None
        };
        tx.send((request, ticket)).map_err(|_| ())
    }

    pub(super) fn accept(&mut self, tx: &Sender<Command>) -> Result<(), ()> {
        self.uploading = None;
        for request in self.waiting.take().unwrap_or_default() {
            // The ordered worker checks the ticket again on handoff.
            tx.send((request, None)).map_err(|_| ())?;
        }
        Ok(())
    }

    pub(super) fn reject(
        &mut self,
        sid: &str,
        sends: &InterruptSends,
        emit: &dyn Fn(ConnectionOutput),
    ) {
        if let Some(ticket) = self.uploading.take() {
            ticket.claim();
        }
        self.waiting = None;
        // Include items released to the ordered worker but still decoding.
        // Claim under the same lock as Take back, then notify outside it.
        let pending = std::mem::take(&mut *sends.lock().unwrap());
        for (client_id, state) in pending {
            if state == InterruptSend::Waiting {
                emit(ConnectionOutput::FollowUpNotSent {
                    session_id: sid.into(),
                    client_id,
                    message: UPLOAD_ENDED,
                });
            }
        }
    }
}
