//! Confirmed preflight rejections stay with their exact local row, not the
//! transient banner. An ambiguous result is never an invitation to resend.
use super::{Role, SessionImage, SessionState};
use crate::connection::{UPLOAD_STOPPED, VIDEO_PREVIEW_FAILED};
use crate::execution::{LOGIN_REFRESH_FAILED, VIDEO_UNSUPPORTED};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum DirectIssue {
    Unknown,
    Rejected {
        reason: &'static str,
        generated_caption: bool,
    },
}

impl SessionState {
    pub(super) fn reject_direct_prompt(&mut self, message: &str) {
        if !self.live_direct_turn() {
            return;
        }
        let reason = match message {
            UPLOAD_STOPPED => UPLOAD_STOPPED,
            VIDEO_PREVIEW_FAILED => VIDEO_PREVIEW_FAILED,
            VIDEO_UNSUPPORTED => VIDEO_UNSUPPORTED,
            LOGIN_REFRESH_FAILED => LOGIN_REFRESH_FAILED,
            _ => return,
        };
        let Some(id) = self.local_turn.outgoing else {
            return;
        };
        // Never reclassify an attached history row, a newer prompt, or a turn
        // which already produced output (including a tool side effect).
        let Some(row) = self
            .transcript
            .iter_mut()
            .skip(self.history_len)
            .rev()
            .find(|row| !row.is_queued)
        else {
            return;
        };
        if row.id != id || row.role != Role::User {
            return;
        }
        row.is_queued = true;
        self.direct_unconfirmed.as_mut().unwrap().insert(
            id,
            DirectIssue::Rejected {
                reason,
                generated_caption: self.local_turn.generated_caption,
            },
        );
    }

    pub(super) fn reject_follow_up(
        &mut self,
        session: &str,
        client_id: &str,
        reason: &'static str,
    ) {
        if self.session_id.as_deref() != Some(session) || self.direct_unconfirmed.is_none() {
            return;
        }
        let Some(id) = self
            .interrupt_receipts
            .iter()
            .find_map(|(&id, value)| (value == client_id).then_some(id))
        else {
            return;
        };
        let Some((n, _)) = self.pending_position(id) else {
            return;
        };
        self.pending_interrupts.remove(n);
        self.interrupt_receipts.remove(&id);
        self.direct_unconfirmed.as_mut().unwrap().insert(
            id,
            DirectIssue::Rejected {
                reason,
                generated_caption: self.attachment_only.remove(&id),
            },
        );
        self.error_banner = Some(reason.to_owned());
    }

    pub fn rejection(&self, id: u64) -> Option<&'static str> {
        match self.direct_unconfirmed.as_ref()?.get(&id)? {
            DirectIssue::Rejected { reason, .. } => Some(*reason),
            DirectIssue::Unknown => None,
        }
    }

    /// Explicit user action only. Never take an uncertain delivery or a row
    /// whose receipt has already been applied, even if the text is identical.
    pub fn take_rejected_prompt(&mut self, id: u64) -> Option<(String, Vec<SessionImage>)> {
        let issues = self.direct_unconfirmed.as_mut()?;
        let DirectIssue::Rejected {
            generated_caption, ..
        } = *issues.get(&id)?
        else {
            return None;
        };
        let index = self
            .transcript
            .iter()
            .position(|e| e.id == id && e.role == Role::User && e.is_queued)?;
        issues.remove(&id);
        let row = self.transcript.remove(index);
        let images = self.images.remove(&id).unwrap_or_default();
        Some((
            if generated_caption {
                String::new()
            } else {
                row.text
            },
            images,
        ))
    }
}
