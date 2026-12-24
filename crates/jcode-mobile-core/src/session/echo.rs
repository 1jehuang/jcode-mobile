//! History has prompt ordinals, not client IDs. It may refresh presentation
//! after delivery, but it can never acknowledge or remove a queued request.
use super::{HashMap, HashSet, Role, SessionImage, SessionState, TranscriptEntry};

#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct PromptEchoes {
    // A delayed, shorter snapshot must not make an old caption eligible again.
    seen: usize,
    // The daemon joins adjacent user inputs with a blank line. Only the
    // receipt knows which exact local rows belong to one stored prompt.
    groups: HashMap<u64, Vec<u64>>,
    // First new snapshot ordinal observed while waiting for this receipt.
    raced: HashMap<u64, usize>,
}

fn omitted(originals: &[SessionImage], stored: &[SessionImage]) -> bool {
    // A Direct sheet is the only link from history back to the local clip.
    // A bare caption, even in the same slot, cannot establish that identity.
    if has_sheet(originals) { return false; }
    stored.is_empty() || (stored.len() < originals.len()
        && originals.iter().filter(|p| p.file_name().is_some()).eq(stored))
}

fn has_sheet(media: &[SessionImage]) -> bool {
    media.iter().any(|item| item.sheet_id().is_some())
}

fn compatible(originals: &[SessionImage], stored: &[SessionImage], direct: bool) -> bool {
    // Restored files are appended after SDK media regardless of draft order.
    let file = |p: &&SessionImage| p.file_name().is_some();
    if !originals.iter().filter(file).eq(stored.iter().filter(file)) { return false; }
    let mut local = originals.iter().filter(|p| !file(p));
    for image in stored.iter().filter(|p| !file(p)) {
        let Some(source) = local.next() else { return false };
        // Direct Cloud sends a JPEG contact sheet instead of the clip.
        if direct && image.media_type == "image/jpeg" && source.sheet_id() == Some(image.id) { continue; }
        if source.id != image.id || source.media_type != image.media_type { return false; }
    }
    local.next().is_none()
}

impl SessionState {
    /// Reuse media only for the unchanged, overlapping prefix. A fresh entry
    /// ID or a window moving forward does not change its absolute prompt slot.
    pub(super) fn carry_prompt_media(
        &mut self,
        old_base: Option<usize>,
        prefix: usize,
        history: &[TranscriptEntry],
        images: &mut HashMap<u64, Vec<SessionImage>>,
    ) {
        if images.is_empty() { return; }
        let (Some(old), Some(new)) = (old_base, self.hidden_user_prompts) else { return };
        let prior = self.transcript[..prefix].iter().filter(|e| e.is_prompt());
        let current = history.iter().filter(|e| e.is_prompt()).skip(old.saturating_sub(new));
        for (before, now) in prior.skip(new.saturating_sub(old)).zip(current) {
            if before.text != now.text { break; }
            let Some(media) = images.remove(&before.id) else { continue };
            let stored = self.images_for(now.id);
            let missing = omitted(&media, stored);
            if !missing && !compatible(&media, stored, self.direct_unconfirmed.is_some()) { break; }
            if missing || has_sheet(&media) {
                self.images.insert(now.id, media);
            }
        }
    }

    pub(super) fn record_receipt(&mut self, ids: &[u64]) {
        let raced = ids.iter().all(|id| self.prompt_echoes.raced.contains_key(id));
        if ids.len() > 1 {
            self.prompt_echoes.groups.insert(ids[0], ids.to_vec());
        }
        if raced { self.reconcile_prompt_echoes(self.prompt_echoes.seen, false, &[], &HashMap::new()); }
    }

    /// Each new stored prompt can replace at most one live prompt (or one
    /// complete receipt group). Never search the old history by caption.
    pub(super) fn reconcile_prompt_echoes(
        &mut self,
        end: usize,
        known_window: bool,
        settled: &[TranscriptEntry],
        old_images: &HashMap<u64, Vec<SessionImage>>,
    ) {
        let (history, live) = self.transcript.split_at(self.history_len.min(self.transcript.len()));
        let mut prior = std::mem::take(&mut self.prompt_echoes);
        // A delayed, shorter snapshot can also arrive between turns. Only
        // clearing the transcript should make an old ordinal eligible again.
        self.prompt_echoes.seen = end.max(prior.seen);
        // A completed assistant reply removes its prompt from the live tail.
        // Its sheet is still eligible for this one snapshot, never a later
        // replacement. No media is cached outside the visible transcript.
        let direct = self.direct_unconfirmed.is_some();
        let settled = if direct && !settled.is_empty() && (old_images.values().any(|items| has_sheet(items))
            || live.iter().any(|row| has_sheet(self.images_for(row.id)))) {
            settled
        } else { &[] };
        if settled.is_empty() && !live.iter().any(|row| row.role == Role::User) { return; }
        let uploading = self.local_turn.outgoing.filter(|_| self.uploading_media());
        let prompts: Vec<_> = history.iter().filter(|e| e.is_prompt()).collect();
        let base = self.hidden_user_prompts.unwrap_or_default();
        let mut cursor = base;
        let mut replaced = HashSet::new();
        let candidates: Vec<_> = settled.iter().chain(live).collect();
        let mut rest = candidates.as_slice();
        while let Some(row) = rest.first() {
            if row.role != Role::User {
                rest = &rest[1..];
                continue;
            }
            let completed = rest.len() > live.len();
            let group = prior.groups.remove(&row.id).filter(|ids| {
                rest.iter().take(ids.len()).filter(|e| e.is_prompt()).map(|e| e.id).eq(ids.iter().copied())
            });
            let (rows, next) = rest.split_at(group.as_ref().map_or(1, Vec::len));
            rest = next;
            let since = rows.iter().map(|e| prior.raced.get(&e.id).copied().unwrap_or(prior.seen)).max().unwrap();
            if row.is_queued || Some(row.id) == uploading {
                if self.interrupt_receipts.contains_key(&row.id)
                    || (Some(row.id) == uploading && has_sheet(self.images_for(row.id))) {
                    self.prompt_echoes.raced.insert(row.id, since);
                }
                continue;
            }
            let start = since.max(cursor).saturating_sub(base);
            let caption = group.as_ref().map(|_| rows.iter().map(|e| e.text.as_str()).collect::<Vec<_>>().join("\n\n"));
            let text = caption.as_deref().unwrap_or(&row.text);
            let images = if completed { old_images } else { &self.images };
            let media: Vec<_> = rows.iter().filter_map(|e| images.get(&e.id)).flatten().cloned().collect();
            // Prior photos still own their exact slots, including when a
            // photo has the very same bytes as a later clip's sheet.
            if completed && media.is_empty() { continue; }
            let mut matched = None;
            for (ordinal, prompt) in prompts.iter().enumerate().skip(start) {
                if prompt.text != text { continue; }
                let stored = self.images_for(prompt.id);
                if !stored.is_empty() && compatible(&media, stored, direct) {
                    matched = Some((ordinal, prompt));
                    break;
                }
                // A cached bare caption before an injection isn't enough to
                // identify a late receipt. Keep the live row in that case.
                if !completed && known_window && base + ordinal >= prior.seen && matched.is_none() && omitted(&media, stored) {
                    matched = Some((ordinal, prompt));
                    // Prefer exact anchors over an earlier bare caption, but
                    // leave later slots for deliberate repeated submissions.
                    if media.is_empty() || rest.iter().any(|e| e.is_prompt() && e.text == text
                        && compatible(&media, self.images_for(e.id), false)) { break; }
                }
            }
            let Some((ordinal, target)) = matched else {
                if !completed {
                    // Acceptance can race a second, older refresh that hides
                    // the very slot seen during upload. Keep its original
                    // lower bound until that part of history is visible again.
                    if base + prompts.len() < prior.seen {
                        for entry in rows {
                            if let Some(floor) = prior.raced.get(&entry.id) {
                                self.prompt_echoes.raced.insert(entry.id, *floor);
                            }
                        }
                    }
                    if let Some(ids) = group { self.prompt_echoes.groups.insert(row.id, ids); }
                }
                continue;
            };
            cursor = base + ordinal + 1;
            if !media.is_empty() && (has_sheet(&media) || omitted(&media, self.images_for(target.id))) {
                self.images.insert(target.id, media);
            }
            for entry in rows {
                self.images.remove(&entry.id);
                replaced.insert(entry.id);
                if self.local_turn.prompt_id == Some(entry.id) {
                    self.local_turn.prompt_id = Some(target.id);
                }
            }
        }
        if !replaced.is_empty() {
            self.transcript.retain(|e| !replaced.contains(&e.id));
            for floor in self.prompt_echoes.raced.values_mut() { *floor = (*floor).max(cursor); }
        }
    }
}
