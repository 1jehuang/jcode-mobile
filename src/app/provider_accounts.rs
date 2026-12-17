//! Provider limits belong to a particular runtime or computer, not the
//! Jcode login. Never wake a second workspace just to populate this card.
use super::*;
use jcode_mobile_core::account_usage::{AccountStatus, AccountUsageRow, masked_email};

const LIVE_FOR_MS: u64 = 45_000;
const RUNTIME_FRESH: Duration = Duration::from_secs(300);

struct Group {
    source: String,
    accounts: Vec<AccountUsageRow>,
    active: Option<usize>,
}

fn identity(provider: &'static str, name: &str) -> AccountUsageRow {
    AccountUsageRow {
        provider,
        name: name.to_owned(),
        label: String::new(),
        windows: Vec::new(),
        exhausted: false,
        error: None,
        banked_resets: None,
        banked_expires_at_ms: None,
    }
}

fn provider_name(name: &str) -> &'static str {
    match name.to_ascii_lowercase().as_str() {
        "openai" | "chatgpt" => "openai",
        "anthropic" | "claude" => "anthropic",
        "google" | "antigravity" => "google",
        "gemini" => "gemini",
        _ => "Provider",
    }
}

fn display_provider(row: &AccountUsageRow) -> String {
    if row.provider == "google" {
        "Google".into()
    } else {
        crate::labels::pretty_provider(row.provider)
    }
}

// Separate daemons on a computer can have different warm caches. Prefer
// usable quota windows, then the fuller inventory. Never merge providers by
// their masked names: different accounts can have the same mask.
fn coverage(accounts: &[AccountUsageRow], now: u64) -> (usize, usize) {
    let windows = accounts
        .iter()
        .flat_map(|account| &account.windows)
        .filter(|window| window.resets_at_ms.is_none_or(|at| at > now))
        .count();
    (windows, accounts.len())
}

impl MobileApp {
    fn provider_groups(&self, session: &SessionState, now: u64) -> Vec<Group> {
        let mut groups = Vec::new();
        // A Cloud workspace can be credential-blind. In that case show only
        // the route actually in use, not every possible model in the picker.
        if !self.session_is_local_chat(session) && session.phase == ConnectionPhase::Connected {
            let mut accounts = if session
                .account_usage_received
                .is_some_and(|at| at.elapsed() < RUNTIME_FRESH)
            {
                session.account_usage.clone()
            } else {
                Vec::new()
            };
            let mut active = accounts
                .iter()
                .position(|row| session.is_active_account(row));
            if active.is_none() {
                let provider = provider_name(session.provider_name.as_deref().unwrap_or_default());
                let method = match session.auth_method.as_deref() {
                    Some("api_key") => Some("API key"),
                    Some("oauth") => session
                        .account_masked_email
                        .as_deref()
                        .and_then(masked_email)
                        .or_else(|| accounts.is_empty().then_some("OAuth")),
                    _ => None,
                };
                if let Some(name) = method {
                    active = Some(accounts.len());
                    accounts.push(identity(provider, name));
                }
            }
            if !accounts.is_empty() {
                groups.push(Group {
                    source: "Cloud workspace".into(),
                    accounts,
                    active,
                });
            }
        }
        // Each daemon publishes inventory on one live row, not necessarily
        // the open chat. Preserve the first appearance of each computer.
        let live = self.synced.sessions.iter().filter(|row| {
            row.can_message()
                && self
                    .synced
                    .last_live(&row.session_id)
                    .is_some_and(|at| now.saturating_sub(at) < LIVE_FOR_MS)
        });
        let mut computers: Vec<(Option<&str>, &[AccountUsageRow])> = Vec::new();
        for row in live.clone() {
            let Some(context) = &row.context else {
                continue;
            };
            let host = row.host.as_deref();
            let accounts = context.account_usage.as_slice();
            if accounts.is_empty() {
                continue;
            }
            if let Some((_, best)) = computers.iter_mut().find(|(name, _)| *name == host) {
                if coverage(accounts, now) > coverage(best, now) {
                    *best = accounts;
                }
            } else {
                computers.push((host, accounts));
            }
        }
        for (host, accounts) in computers {
            let active_email = live
                .clone()
                .find(|s| {
                    s.host.as_deref() == host && Some(&s.session_id) == session.session_id.as_ref()
                })
                .and_then(|s| s.context.as_ref())
                .filter(|c| c.auth_method.as_deref() == Some("oauth"))
                .and_then(|c| c.account_masked_email.as_deref())
                .and_then(masked_email);
            let active = active_email.and_then(|email| {
                let mut matches = accounts.iter().enumerate().filter(|(_, a)| a.name == email);
                let (index, _) = matches.next()?;
                matches.next().is_none().then_some(index)
            });
            let source = host
                .filter(|s| {
                    !s.trim().is_empty()
                        && s.len() <= 100
                        && !s.contains(['@', '/', '\\', '='])
                        && !s.chars().any(char::is_control)
                })
                .map_or_else(
                    || "Computer".to_string(),
                    |host| format!("Computer · {host}"),
                );
            groups.push(Group {
                source,
                accounts: accounts.to_vec(),
                active,
            });
        }
        for group in &mut groups {
            for account in &mut group.accounts {
                account.discard_expired(now);
            }
        }
        groups
    }

    pub(in crate::app) fn home_accounts(
        &self,
        session: &SessionState,
        t: &Theme,
    ) -> Option<AnyElement> {
        if self.account.is_none() {
            return None;
        }
        let now = sidebar::now_ms();
        let groups = self.provider_groups(session, now);
        if groups.is_empty() && session.account_usage_received.is_none() {
            return None;
        }
        Some(
            div()
                .debug_selector(|| "home-accounts".into())
                .w_full()
                .min_w_0()
                .flex_none()
                .flex()
                .flex_col()
                .rounded(px(14.))
                .px(px(12.))
                .py(px(10.))
                .mb(px(8.))
                .ink_border(14., t.text_muted)
                .child(
                    label("Accounts & limits", t.text_strong, 13.)
                        .font_weight(gpui::FontWeight::SEMIBOLD),
                )
                .child(contents(&groups, now, t))
                .into_any_element(),
        )
    }

    pub(in crate::app) fn drawer_accounts(&self, t: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let now = sidebar::now_ms();
        let groups = self.provider_groups(&self.session, now);
        let expanded = self.synced.accounts_expanded;
        let total: usize = groups.iter().map(|g| g.accounts.len()).sum();
        let active = groups
            .iter()
            .find_map(|g| g.active.and_then(|i| g.accounts.get(i)));
        let shortest = active.and_then(|a| a.windows.iter().min_by_key(|w| w.left_pct));
        div()
            .flex_none()
            .min_w_0()
            .flex()
            .flex_col()
            .mx(px(8.))
            .mb(px(4.))
            .px(px(8.))
            .rounded(px(12.))
            .ink_border(12., t.text_muted)
            .child(
                div()
                    .id("drawer-accounts")
                    .debug_selector(|| "drawer-accounts".into())
                    .a11y_button(if expanded {
                        "Collapse accounts and limits"
                    } else {
                        "Show accounts and limits"
                    })
                    .min_h(px(44.))
                    .w_full()
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(px(7.))
                    .cursor_pointer()
                    .child(
                        label("Accounts & limits", t.text_strong, 12.)
                            .min_w_0()
                            .flex_1()
                            .truncate(),
                    )
                    .when_some(shortest.filter(|_| !expanded), |d, w| {
                        d.child(label(
                            format!("{} {}%", w.label, w.left_pct),
                            color(w.left_pct, t),
                            11.,
                        ))
                    })
                    .when(total > 0 && (expanded || shortest.is_none()), |d| {
                        d.child(label(total.to_string(), t.text_secondary, 11.))
                    })
                    .child(label(
                        if expanded { "▴" } else { "▾" },
                        t.text_secondary,
                        13.,
                    ))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.synced.accounts_expanded = !this.synced.accounts_expanded;
                        if this.synced.accounts_expanded {
                            this.refresh_synced_sessions(cx);
                            if this.session.phase == ConnectionPhase::Connected
                                && !this.is_local_chat()
                                && this
                                    .session
                                    .account_usage_received
                                    .is_none_or(|at| at.elapsed() >= Duration::from_secs(30))
                            {
                                this.send(|id| Request::AccountUsage { id });
                            }
                        }
                        cx.notify();
                    })),
            )
            .when(expanded, |d| {
                d.child(
                    contents(&groups, now, t)
                        .debug_selector(|| "drawer-limits".into())
                        .pb(px(10.)),
                )
            })
            .into_any_element()
    }
}

fn contents(groups: &[Group], now: u64, t: &Theme) -> gpui::Div {
    let mut col = div().w_full().min_w_0().flex().flex_col().gap(px(8.));
    if groups.is_empty() {
        return col.child(
            label(
                "No limits reported by this workspace or a live computer.",
                t.text_secondary,
                11.,
            )
            .pt(px(6.))
            .whitespace_normal(),
        );
    }
    for group in groups {
        col = col.child(
            label(group.source.clone(), t.text_secondary, 11.)
                .truncate()
                .pt(px(6.)),
        );
        for (i, account) in group.accounts.iter().enumerate() {
            col = col.child(account_row(account, group.active == Some(i), now, t));
        }
    }
    col
}

fn color(left: u8, t: &Theme) -> Hsla {
    match left {
        0 => t.error,
        1..=25 => t.warning,
        _ => t.ok,
    }
}

fn remaining(now: u64, until: u64) -> String {
    let minutes = until.saturating_sub(now).div_ceil(60_000);
    let hours = minutes / 60;
    if hours >= 24 {
        format!("{}d {}h", hours / 24, hours % 24)
    } else if hours > 0 {
        format!("{hours}h {}m", minutes % 60)
    } else {
        format!("{minutes}m")
    }
}

pub(super) fn account_row(row: &AccountUsageRow, active: bool, now: u64, t: &Theme) -> gpui::Div {
    let dot = match row.status() {
        AccountStatus::Available => t.ok,
        AccountStatus::Unknown if row.error.is_some() => t.warning,
        AccountStatus::Unknown => t.text_muted,
        AccountStatus::Exhausted => t.error,
    };
    let mut col = div()
        .w_full()
        .min_w_0()
        .flex_none()
        .flex()
        .flex_col()
        .gap(px(3.))
        .child(
            div()
                .w_full()
                .min_w_0()
                .flex()
                .items_center()
                .gap(px(6.))
                .child(div().flex_none().size(px(6.)).rounded_full().bg(dot))
                .child(label(display_provider(row), t.text_strong, 12.).flex_none())
                .child(
                    label(row.name.clone(), t.text_secondary, 11.5)
                        .min_w_0()
                        .flex_1()
                        .truncate(),
                )
                .when(active, |d| d.child(label("current", t.ok, 10.).flex_none())),
        );
    for window in &row.windows {
        let tint = color(window.left_pct, t);
        // Match the TUI: bars fill with usage, the number reports what remains.
        col = col.child(
            div()
                .w_full()
                .min_w_0()
                .pl(px(12.))
                .flex()
                .items_center()
                .gap(px(6.))
                .child(label(window.label.clone(), t.text_secondary, 11.).flex_none())
                .child(
                    div()
                        .h(px(4.))
                        .flex_1()
                        .min_w_0()
                        .rounded_full()
                        .bg(with_alpha(t.text_muted, 0.28))
                        .child(
                            div()
                                .h_full()
                                .rounded_full()
                                .bg(tint)
                                .w(gpui::relative(f32::from(100 - window.left_pct) / 100.)),
                        ),
                )
                .child(label(format!("{}% left", window.left_pct), tint, 11.5).flex_none())
                .when_some(window.resets_at_ms, |d, ms| {
                    d.child(
                        label(format!("↻ {}", remaining(now, ms)), t.text_secondary, 10.5)
                            .flex_none(),
                    )
                }),
        );
    }
    if let Some(count) = row.banked_resets {
        let suffix = if count == 1 { "" } else { "s" };
        let expiry = row
            .banked_expires_at_ms
            .map(|ms| format!(" · expires in {}", remaining(now, ms)))
            .unwrap_or_default();
        col = col.child(
            label(
                format!("{count} reset{suffix} available{expiry}"),
                t.ok,
                11.,
            )
            .pl(px(12.)),
        );
    }
    let status = row
        .error
        .as_deref()
        .or_else(|| {
            (row.exhausted && !row.windows.iter().any(|w| w.left_pct == 0))
                .then_some("Limit reached")
        })
        .or_else(|| {
            (row.windows.is_empty() && row.name != "API key").then_some("Limits unavailable")
        });
    col.when_some(status, |d, note| {
        d.child(
            label(
                note.to_owned(),
                if row.error.is_some() {
                    t.warning
                } else {
                    t.text_secondary
                },
                11.,
            )
            .pl(px(12.)),
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::navigation_coverage::{draw, drawer, mount, tap};
    use gpui::TestAppContext;
    use jcode_mobile_core::mobile_sync::SyncedSession;
    use serde_json::json;

    fn laptop(id: &str, host: &str, live: bool) -> SyncedSession {
        serde_json::from_value(json!({
            "session_id":id, "source":"local", "host":host, "live":live, "title":"Work",
            "context":{"runtime":"serverless", "account_usage":[
                {"provider":"openai","auth_method":"oauth","email":"a***z@example.test",
                "banked_resets":1, "banked_expires_at_ms":sidebar::now_ms()+86_400_000,
                "windows":[{"label":"5h","left_pct":0,"resets_at_ms":sidebar::now_ms()+3_600_000},{"label":"7d","left_pct":22}]},
                {"provider":"anthropic","auth_method":"oauth","status":"expired","email":"private@example.test"},
                {"provider":"google","auth_method":"api_key"}
            ]}
        })).unwrap()
    }

    #[gpui::test]
    fn same_computer_uses_one_complete_live_report_regardless_of_list_order(
        cx: &mut TestAppContext,
    ) {
        let (view, cx) = mount(cx);
        view.update(cx, |app, _| {
            let now = sidebar::now_ms();
            let mut partial = laptop("partial", "laptop", true);
            partial.context.as_mut().unwrap().account_usage.pop();
            let complete = laptop("complete", "laptop", true);
            let mut stale = laptop("stale", "laptop", true);
            let rows = &mut stale.context.as_mut().unwrap().account_usage;
            rows.push(identity("gemini", "API key"));
            for window in &mut rows[0].windows {
                window.resets_at_ms = Some(now);
            }
            let mut active = SessionState::default();
            active.session_id = Some("partial".into());
            let context = partial.context.as_mut().unwrap();
            context.auth_method = Some("oauth".into());
            context.account_masked_email = Some("a***z@example.test".into());
            for reports in [
                vec![partial.clone(), stale.clone(), complete.clone()],
                vec![complete.clone(), stale, partial.clone()],
            ] {
                app.synced = Default::default();
                app.synced.replace_sessions(reports);
                let groups = app.provider_groups(&active, now);
                assert_eq!(groups.len(), 1);
                assert_eq!(
                    groups[0].accounts,
                    complete.context.as_ref().unwrap().account_usage
                );
                assert_eq!(groups[0].active, Some(0));
            }
            app.synced.replace_sessions(vec![partial]);
            assert_eq!(app.provider_groups(&active, now)[0].accounts.len(), 2);
        });
    }

    #[gpui::test]
    fn home_and_drawer_show_live_limits_without_changing_sessions(cx: &mut TestAppContext) {
        let (view, cx) = mount(cx);
        view.update(cx, |app, cx| {
            app.synced.replace_sessions(vec![
                laptop("one", "laptop", true),
                laptop("two", "laptop", true),
                laptop("old", "hidden", false),
            ]);
            let now = sidebar::now_ms();
            let groups = app.provider_groups(&app.session, now);
            assert_eq!(groups.len(), 1);
            assert_eq!(groups[0].source, "Computer · laptop");
            assert_eq!(groups[0].accounts.len(), 3);
            assert_eq!(groups[0].accounts[0].windows[1].left_pct, 22);
            assert_eq!(
                groups[0].accounts[1].error.as_deref(),
                Some("Login expired")
            );
            assert!(
                app.provider_groups(&app.session, now + LIVE_FOR_MS)
                    .is_empty()
            );
            cx.notify();
        });
        draw(cx);
        let home = cx.debug_bounds("home-accounts").unwrap();
        assert!(home.size.height > px(100.) && home.right() <= px(390.));
        assert!(home.bottom() <= cx.debug_bounds("local-session-0").unwrap().top());
        drawer(&view, cx);
        draw(cx);
        assert!(cx.debug_bounds("drawer-limits").is_none());
        tap(cx, "drawer-accounts");
        draw(cx);
        let limits = cx.debug_bounds("drawer-limits").unwrap();
        assert!(limits.size.height > px(100.));
        assert!(limits.bottom() <= cx.debug_bounds("drawer-overview").unwrap().bottom());
        tap(cx, "drawer-accounts");
        draw(cx);
        assert!(cx.debug_bounds("drawer-limits").is_none());
        view.update(cx, |app, cx| {
            assert!(app.session.session_id.is_none());
            assert!(app.session.transcript.is_empty());
            app.synced
                .replace_sessions(vec![laptop("one", "laptop", false)]);
            cx.notify();
        });
        draw(cx);
        assert!(cx.debug_bounds("home-accounts").is_none());
    }

    #[gpui::test]
    fn provider_identity_never_uses_cloud_login_or_crosses_hosts(cx: &mut TestAppContext) {
        let (view, cx) = mount(cx);
        view.update(cx, |app, _| {
            let now = sidebar::now_ms();
            app.session.phase = ConnectionPhase::Connected;
            app.session.provider_name = Some("OpenAI".into());
            app.session.auth_method = Some("oauth".into());
            app.session.account_masked_email = Some("unmasked@example.test".into());
            app.synced.replace_sessions(vec![
                laptop("one", "laptop-a", true),
                laptop("two", "laptop-b", true),
            ]);
            let groups = app.provider_groups(&app.session, now);
            assert_eq!(groups.len(), 3);
            assert_eq!(groups[0].accounts[0].name, "OAuth");
            assert!(groups[0].accounts[0].windows.is_empty());
            assert!(groups[1].active.is_none() && groups[2].active.is_none());
            assert_eq!(groups[1].source, "Computer · laptop-a");
            assert_eq!(groups[2].source, "Computer · laptop-b");
            app.session.account_masked_email = Some("a***z@example.test".into());
            let groups = app.provider_groups(&app.session, now);
            assert_eq!(groups[0].accounts[0].name, "a***z@example.test");
            assert!(groups[1].active.is_none());
            assert!(groups[0].accounts[0].windows.is_empty());
        });
    }

    #[test]
    fn reset_countdowns_are_short_and_never_negative() {
        assert_eq!(remaining(5, 4), "0m");
        assert_eq!(remaining(0, 1), "1m");
        assert_eq!(remaining(0, 291 * 60_000), "4h 51m");
        assert_eq!(remaining(0, 133 * 3_600_000), "5d 13h");
    }
}
