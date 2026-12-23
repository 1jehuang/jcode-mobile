//! Startup discovery adds tabs without fetching every history or disturbing the active editor.
use super::*;

impl MobileApp {
    pub(super) fn seed_startup_tab(
        &mut self,
        session: SessionState,
        cx: &mut Context<Self>,
    ) -> Option<u64> {
        let sid = session.session_id.as_deref()?;
        if self.account.is_none()
            || sid.trim().is_empty()
            || self.synced.layout.history.dismissed(sid)
            || self.session.session_id.as_deref() == Some(sid)
            || self
                .parked
                .iter()
                .any(|p| p.session.session_id.as_deref() == Some(sid))
        {
            return None;
        }
        let id = self.next_tab;
        self.next_tab += 1;
        self.tab_order.push(id);
        let preview_composer = cx.new(|cx| {
            let mut input = TextInput::new("Message…", cx);
            input.bare = true;
            input.max_lines = 6;
            input.read_only = true;
            input
        });
        self.parked.push(ParkedTab {
            id,
            lazy_startup: true,
            session,
            connection: None,
            preview_composer,
            scroll: ScrollHandle::new(),
            todos_expanded: false,
            todo_scroll: ScrollHandle::new(),
            draft: InputDraft::default(),
            follow: true,
            preview_activity_orb: cx.new(|_| inline_orb()),
            preview_status_orb: cx.new(|_| inline_orb()),
            auto_send: None,
            auto_send_path: self.phone_path_epoch,
            expanded_notices: Default::default(),
            attachments: vec![],
        });
        Some(id)
    }
}

#[cfg(test)]
mod tests {
    use super::super::navigation_coverage::mount;
    use super::*;
    use gpui::TestAppContext;

    fn session(id: &str) -> SessionState {
        let mut session = SessionState::default();
        session.session_id = Some(id.into());
        session
    }

    #[gpui::test]
    fn startup_catalog_ignores_cache_and_restores_once_even_from_a_parked_socket(
        cx: &mut TestAppContext,
    ) {
        let (view, cx) = mount(cx);
        let (tx, rx) = unbounded();
        view.update(cx, |app, cx| {
            app.pump(app.active_tab, rx, cx);
            app.session.session_id = Some("origin".into());
            app.new_tab(cx);
        });
        let rows = |id: &str| {
            serde_json::from_value(serde_json::json!([
                {"session_id": id, "status": "idle", "updated_at_ms": sidebar::now_ms()}
            ]))
            .unwrap()
        };
        tx.unbounded_send(ConnectionOutput::CachedSessions(rows("cached")))
            .unwrap();
        tx.unbounded_send(ConnectionOutput::Event(
            jcode_mobile_core::ApiEvent::Sessions {
                sessions: rows("ordinary-sidebar-refresh"),
            },
        ))
        .unwrap();
        cx.run_until_parked();
        view.read_with(cx, |app, _| assert_eq!(app.tab_order.len(), 2));
        let live = |id: &str| ConnectionOutput::StartupSessions(rows(id));
        tx.unbounded_send(live("from-live-catalog")).unwrap();
        cx.run_until_parked();
        view.update(cx, |app, cx| {
            let restored = app
                .parked
                .iter()
                .find(|p| p.session.session_id.as_deref() == Some("from-live-catalog"))
                .unwrap()
                .id;
            assert_eq!(app.active_tab, 1);
            app.close_tab(restored, cx);
        });
        tx.unbounded_send(live("later-refresh")).unwrap();
        cx.run_until_parked();
        view.read_with(cx, |app, _| assert_eq!(app.tab_order, [0, 1]));
    }

    #[gpui::test]
    fn startup_tabs_are_lazy_deduplicated_and_preserve_the_active_draft(cx: &mut TestAppContext) {
        let (view, cx) = mount(cx);
        view.update(cx, |app, cx| {
            let original = app.active_tab;
            app.session.session_id = Some("current".into());
            app.composer
                .update(cx, |i, cx| i.set_text("draft in progress", cx));
            assert!(app.seed_startup_tab(session("current"), cx).is_none());
            assert!(app.seed_startup_tab(session(" "), cx).is_none());
            let a = app.seed_startup_tab(session("A"), cx).unwrap();
            let b = app.seed_startup_tab(session("B"), cx).unwrap();
            assert!(app.seed_startup_tab(session("A"), cx).is_none());
            assert_eq!(app.tab_order, [original, a, b]);
            assert_eq!(app.active_tab, original);
            assert!(
                app.parked
                    .iter()
                    .all(|p| p.lazy_startup && p.connection.is_none())
            );
            assert_eq!(app.composer.read(cx).text(), "draft in progress");
            app.focus_tab(a, cx);
            assert_eq!(app.session.session_id.as_deref(), Some("A"));
            app.close_tab(a, cx);
            assert_eq!(app.active_tab, b);
            assert_eq!(app.session.session_id.as_deref(), Some("B"));
            assert!(app.seed_startup_tab(session("A"), cx).is_none());
            app.focus_tab(original, cx);
            assert_eq!(app.composer.read(cx).text(), "draft in progress");
            app.discard_account_workspace(cx);
            assert!(app.seed_startup_tab(session("A"), cx).is_some());
        });
    }
}
