//! Provider limits belong to a particular runtime or computer, not the
//! Jcode login. Never wake a second workspace just to populate this card.
use super::synced_sessions::LIVE_FOR_MS;
use super::*;
use jcode_mobile_core::account_usage::{
    AccountStatus, AccountUsageRow, UsageWindow, masked_email, reported_name,
};
use jcode_mobile_core::mobile_sync::SyncedSession;

const RUNTIME_FRESH: Duration = Duration::from_secs(300);

struct Group {
    workspace: Option<Workspace>, // None for a computer's live report.
    source: String,
    accounts: Vec<AccountUsageRow>,
    active: Option<usize>,
    /// A first-attempt preview is shown first but is never a serving receipt.
    next: bool,
}

impl Group {
    fn primary(&self) -> Option<usize> {
        self.active.or_else(|| self.next.then_some(0))
    }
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
    match crate::labels::pretty_provider(name).as_str() {
        "OpenAI" => "openai",
        "Anthropic" => "anthropic",
        "Antigravity" => "google",
        "Gemini" if name.trim().eq_ignore_ascii_case("google") => "google",
        "Gemini" => "gemini",
        _ => "Provider",
    }
}

fn display_provider(row: &AccountUsageRow) -> String {
    if row.provider == "google" {
        "Google".into()
    } else if row.provider == "Provider" && masked_email(&row.name).is_some() {
        "OAuth".into()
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

/// Select a route only when its identity is unambiguous. An internal OAuth
/// label is stronger than a masked email, which can collide even on one host.
fn matching_routes<'a>(
    session: &'a SessionState,
    accounts: &'a [AccountUsageRow],
) -> impl Iterator<Item = usize> + 'a {
    let provider = provider_name(session.provider_name.as_deref().unwrap_or_default());
    let label = session.account_label.as_deref().filter(|s| !s.is_empty());
    let email = session
        .account_masked_email
        .as_deref()
        .and_then(masked_email);
    accounts.iter().enumerate().filter_map(move |(index, row)| {
        (session.auth_method.as_deref() != Some("api_key")
            && row.provider == provider
            && match label {
                Some(label) => {
                    row.label == label
                        && !email
                            .zip(masked_email(&row.name))
                            .is_some_and(|(a, b)| a != b)
                }
                None => email == Some(row.name.as_str()),
            })
        .then_some(index)
    })
}

fn current_route(session: &SessionState, accounts: &mut Vec<AccountUsageRow>) -> Option<usize> {
    {
        let mut matches = matching_routes(session, accounts);
        if let Some(index) = matches.next() {
            return matches.next().is_none().then_some(index);
        }
    }
    // A credential-blind Cloud workspace may only report the active route.
    // Never list all model-picker choices or use the phone's login as a hint.
    let provider = provider_name(session.provider_name.as_deref().unwrap_or_default());
    let email = session
        .account_masked_email
        .as_deref()
        .and_then(masked_email);
    let name = reported_name(session.auth_method.as_deref()?, email)?;
    if (name == "OAuth" && !accounts.is_empty()) || (provider == "Provider" && email.is_none()) {
        return None;
    }
    accounts.push(identity(provider, name));
    Some(accounts.len() - 1)
}

#[derive(Default)]
struct Computer<'a> {
    host: Option<&'a str>,
    inventory: &'a [AccountUsageRow],
    routes: Vec<&'a str>,
    active_email: Option<&'a str>,
}

/// Only attributable, unexpired windows cross into the composer. No account
/// identifier (including the internal routing label) is needed for display.
pub(super) struct Limits<'a> {
    pub windows: Vec<&'a UsageWindow>,
    pub expires_at_ms: u64,
}

/// Direct Cloud reports its first attempt separately from a serving receipt.
/// Only a blank tab uses this hint. Never write it back as the current credential.
fn next_account(session: &SessionState) -> Option<AccountUsageRow> {
    if session.phase != ConnectionPhase::Connected
        || session.cloud_workspace() != Workspace::Execution
        || session.session_id.as_deref().is_none_or(str::is_empty)
        || !session.transcript.is_empty()
        || session.is_processing
    {
        return None;
    }
    let route = session.serving_route.as_ref()?;
    if route.auth_method.is_some() {
        return None;
    }
    // A legacy or ambiguous selection still identifies a provider and
    // method. Display those without attaching an arbitrary login's quota.
    let name = reported_name(
        route.selected_auth_method?,
        route.selected_account_masked_email.as_deref(),
    )?;
    Some(identity(route.provider?, name))
}

/// Select the reported row, not an inventory's first login. A connected
/// computer can report limits for the Cloud login. Keep its source visible
/// and never borrow a VM's unrelated inventory or resolve a mask collision.
fn preview_row(groups: &[Group], next: &AccountUsageRow) -> Option<(usize, usize)> {
    masked_email(&next.name)?;
    let mut matches = groups
        .iter()
        .enumerate()
        .filter(|(_, group)| matches!(group.workspace, None | Some(Workspace::Execution)))
        .flat_map(|(g, group)| {
            group
                .accounts
                .iter()
                .enumerate()
                .filter_map(move |(i, row)| {
                    (row.provider == next.provider && row.name == next.name).then_some((g, i))
                })
        });
    let only = matches.next()?;
    matches.next().is_none().then_some(only)
}

fn put_next_first(groups: &mut Vec<Group>, next: AccountUsageRow) {
    if let Some((source, index)) = preview_row(groups, &next) {
        // Only reorder this projection. The stored reports and every other
        // account keep their order, including when the tab changes models.
        groups[..=source].rotate_right(1);
        groups[0].accounts[..=index].rotate_right(1);
        groups[0].next = true;
    } else {
        // Identity is known even without a fresh reading. Don't substitute
        // a different account's limits, or mark a computer as the executor.
        groups.insert(
            0,
            Group {
                workspace: Some(Workspace::Execution),
                source: "Cloud chat".into(),
                accounts: vec![next],
                active: None,
                next: true,
            },
        );
    }
}

fn compact_home(groups: &mut Vec<Group>) -> Option<usize> {
    let total = groups.iter().map(|g| g.accounts.len()).sum::<usize>();
    let Some((source, index)) = groups
        .iter()
        .enumerate()
        .find_map(|(g, group)| group.primary().map(|i| (g, i)))
    else {
        // Still connecting or an older runtime. Keep a small inventory, but
        // don't imply the first row of a larger one will serve the next turn.
        let windows = groups
            .iter()
            .flat_map(|g| &g.accounts)
            .map(|a| a.windows.len())
            .sum::<usize>();
        if total <= 3 && windows <= 6 {
            return None;
        }
        groups.clear();
        return Some(total);
    };
    let mut group = groups.swap_remove(source);
    group.accounts = vec![group.accounts.swap_remove(index)];
    group.active = (group.active == Some(index)).then_some(0);
    groups.clear();
    groups.push(group);
    (total > 1).then_some(total)
}

impl MobileApp {
    // These tabs belong to the current sign-in and are destroyed on account
    // replacement. Lazy catalog entries and local chat tabs are not runtimes.
    fn connected_cloud_tabs(&self) -> impl Iterator<Item = (&SessionState, Option<&Connection>)> {
        std::iter::once((&self.session, self.connection.as_ref()))
            .chain(
                self.parked
                    .iter()
                    .filter(|p| !p.lazy_startup)
                    .map(|p| (&p.session, p.connection.as_ref())),
            )
            .filter(|(s, _)| {
                s.phase == ConnectionPhase::Connected && !self.session_is_local_chat(s)
            })
    }

    /// A usage request enumerates the workspace, not a single chat. Refresh
    /// once per already-connected workspace, with the focused tab first.
    pub(super) fn refresh_connected_limits(&self) {
        if self.offline || self.account.is_none() {
            return;
        }
        let mut seen = Vec::new();
        for (session, connection) in self.connected_cloud_tabs() {
            let Some(connection) = connection else {
                continue;
            };
            let workspace = session.cloud_workspace();
            if seen.contains(&workspace) {
                continue;
            }
            seen.push(workspace);
            if session
                .account_usage_received
                .is_none_or(|at| at.elapsed() >= Duration::from_secs(30))
            {
                connection.send(|id| Request::AccountUsage { id });
            }
        }
    }

    fn workspace_report<'a>(
        &'a self,
        current: Option<&'a SessionState>,
        workspace: Workspace,
    ) -> Option<&'a SessionState> {
        self.connected_cloud_tabs()
            .map(|(s, _)| s)
            .chain(current)
            .filter(|s| {
                s.cloud_workspace() == workspace
                    && s.account_usage_received
                        .is_some_and(|at| at.elapsed() < RUNTIME_FRESH)
            })
            .max_by_key(|s| s.account_usage_received)
    }

    fn live_reports(&self, now: u64) -> impl Iterator<Item = (&SyncedSession, u64)> {
        self.synced.sessions.iter().filter_map(move |row| {
            let until = self
                .synced
                .last_live(&row.session_id)?
                .saturating_add(LIVE_FOR_MS);
            (row.can_message() && until > now).then_some((row, until))
        })
    }

    fn computer_account<'a>(
        &'a self,
        tab: u64,
        local: &'a SyncedSession,
        now: u64,
    ) -> Option<(&'a AccountUsageRow, u64)> {
        let context = local.context.as_ref()?;
        let email = masked_email(context.account_masked_email.as_deref()?)?;
        if !local.can_message() || context.auth_method.as_deref() != Some("oauth") {
            return None;
        }
        // A regular transcript poll may carry this chat's own report. Don't
        // renew an older catalog inventory just because we saw its host again.
        let id = &local.session_id;
        let polled = self.computer_context_poll_ms(tab);
        let (route, until) = if polled > self.synced.last_live(id) {
            (local, polled?.saturating_add(LIVE_FOR_MS))
        } else {
            self.live_reports(now).find(|(s, _)| &s.session_id == id)?
        };
        let reported = route.context.as_ref()?;
        if until <= now
            || local.host != route.host
            || context.auth_method != reported.auth_method
            || context.account_masked_email != reported.account_masked_email
        {
            return None;
        }
        let host = local.host.as_deref().filter(|h| !h.trim().is_empty());
        let others = self
            .live_reports(now)
            .filter(|(s, _)| &s.session_id != id && host.is_some() && host == s.host.as_deref());
        let mut best = (0, 0);
        let mut result = None;
        let mut provider = None;
        for (row, deadline) in std::iter::once((route, until)).chain(others) {
            let Some(inventory) = row.context.as_ref().map(|c| &c.account_usage) else {
                continue;
            };
            let mut matches = inventory.iter().filter(|a| a.name == email);
            let account = matches.next();
            // Repeated inventories are fine. Colliding masks within a report
            // or across provider families cannot identify the serving login.
            if let Some(a) = account {
                if matches.next().is_some() || provider.is_some_and(|p| p != a.provider) {
                    return None;
                }
                provider = Some(a.provider);
            }
            let score = coverage(inventory, now);
            if score > best {
                best = score;
                result = account.map(|a| (a, until.min(deadline)));
            }
        }
        result
    }

    pub(super) fn composer_limits<'a>(
        &'a self,
        session: &'a SessionState,
        tab: u64,
        now: u64,
    ) -> Option<Limits<'a>> {
        self.account.as_ref()?;
        let id = session.session_id.as_deref().filter(|id| !id.is_empty())?;
        let (account, mut expires_at_ms) = if let Some(local) = self.computer_session(tab) {
            if local.session_id != id
                || !matches!(
                    session.phase,
                    ConnectionPhase::Connected | ConnectionPhase::Provisioning { .. }
                )
            {
                return None;
            }
            self.computer_account(tab, local, now)?
        } else {
            if session.phase != ConnectionPhase::Connected || self.session_is_local_chat(session) {
                return None;
            }
            let report = self.workspace_report(Some(session), session.cloud_workspace())?;
            let mut matches = matching_routes(session, &report.account_usage);
            let row = &report.account_usage[matches.next()?];
            if matches.next().is_some() {
                return None;
            }
            let age = report.account_usage_received?.elapsed();
            let ttl = RUNTIME_FRESH.checked_sub(age)?;
            (row, now.saturating_add(ttl.as_millis() as u64))
        };
        if account.error.is_some() || expires_at_ms <= now {
            return None;
        }
        let windows: Vec<_> = account
            .windows
            .iter()
            .filter(|w| w.resets_at_ms.is_none_or(|at| at > now))
            .collect();
        if let Some(reset) = windows.iter().filter_map(|w| w.resets_at_ms).min() {
            expires_at_ms = expires_at_ms.min(reset);
        }
        (!windows.is_empty()).then_some(Limits {
            windows,
            expires_at_ms,
        })
    }

    fn provider_groups(&self, session: &SessionState, now: u64) -> Vec<Group> {
        let mut groups = Vec::new();
        if self.account.is_none() {
            return groups;
        }
        // A new tab can be waiting for its first attachment or Usage reply.
        // Use the newest attached report for each workspace without copying
        // anything into this session or borrowing another chat's selection.
        let current = (session.phase == ConnectionPhase::Connected
            && !self.session_is_local_chat(session))
        .then_some(session);
        for (workspace, source) in [
            (Workspace::Persistent, "Cloud VM"),
            (Workspace::Execution, "Cloud chat"),
            (Workspace::Discover, "Cloud workspace"),
        ] {
            let snapshot = self.workspace_report(current, workspace);
            let mut accounts = snapshot
                .map(|s| s.account_usage.clone())
                .unwrap_or_default();
            let active = current
                .filter(|s| s.cloud_workspace() == workspace)
                .and_then(|s| current_route(s, &mut accounts));
            if !accounts.is_empty() {
                groups.push(Group {
                    workspace: Some(workspace),
                    source: source.into(),
                    accounts,
                    active,
                    next: false,
                });
            }
        }

        // Each daemon publishes inventory on one live row, not necessarily
        // the open chat or even one with messages. Preserve computer order.
        let mut computers: Vec<Computer<'_>> = Vec::new();
        for (row, _) in self.live_reports(now) {
            let Some(context) = &row.context else {
                continue;
            };
            let host = row.host.as_deref().filter(|name| !name.trim().is_empty());
            // Missing host names are not evidence that two sessions share a machine.
            let computer = match computers
                .iter()
                .position(|c| host.is_some() && c.host == host)
            {
                Some(i) => &mut computers[i],
                None => {
                    computers.push(Computer {
                        host,
                        ..Default::default()
                    });
                    computers.last_mut().unwrap()
                }
            };
            let accounts = context.account_usage.as_slice();
            if !accounts.is_empty() && coverage(accounts, now) > coverage(computer.inventory, now) {
                computer.inventory = accounts;
            }
            // A cold usage cache can still report a selected login. Keep
            // these observations separate from the authoritative inventory.
            if let Some(name) = context
                .auth_method
                .as_deref()
                .and_then(|method| reported_name(method, context.account_masked_email.as_deref()))
            {
                if name != "OAuth" && !computer.routes.contains(&name) {
                    computer.routes.push(name);
                }
                if current.is_none() && Some(&row.session_id) == session.session_id.as_ref() {
                    computer.active_email = masked_email(name);
                }
            }
        }
        for computer in computers {
            let accounts = if computer.inventory.is_empty() {
                computer
                    .routes
                    .into_iter()
                    .map(|name| identity("Provider", name))
                    .collect()
            } else {
                computer.inventory.to_vec()
            };
            if accounts.is_empty() {
                continue;
            }
            let active = computer.active_email.and_then(|email| {
                let mut matches = accounts.iter().enumerate().filter(|(_, a)| a.name == email);
                let (index, _) = matches.next()?;
                matches.next().is_none().then_some(index)
            });
            let source = computer
                .host
                .filter(|s| {
                    s.len() <= 100
                        && !s.contains(['@', '/', '\\', '='])
                        && !s.chars().any(char::is_control)
                })
                .map_or_else(
                    || "Computer".to_string(),
                    |host| format!("Computer · {host}"),
                );
            groups.push(Group {
                workspace: None,
                source,
                accounts,
                active,
                next: false,
            });
        }
        for group in &mut groups {
            for account in &mut group.accounts {
                account.discard_expired(now);
            }
        }
        if !groups.iter().any(|g| g.active.is_some())
            && let Some(next) = current.and_then(next_account)
        {
            put_next_first(&mut groups, next);
        }
        groups
    }

    pub(in crate::app) fn home_accounts(
        &self,
        session: &SessionState,
        t: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let now = sidebar::now_ms();
        let mut groups = self.provider_groups(session, now);
        if groups.is_empty() {
            return None;
        }
        let full_count = compact_home(&mut groups);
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
                .child(contents(&groups, now, t, "home-account"))
                .when_some(full_count, |d, total| {
                    d.child(
                        div()
                            .id("home-all-accounts")
                            .debug_selector(|| "home-all-accounts".into())
                            .a11y_button(format!("Show all {total} accounts and limits"))
                            .min_h(px(44.))
                            .flex()
                            .items_center()
                            .cursor_pointer()
                            .child(label(
                                format!("Show all {total} accounts ›"),
                                t.text_strong,
                                12.,
                            ))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.drawer_search
                                    .update(cx, |input, cx| input.set_text("", cx));
                                this.drawer_scroll.set_offset(gpui::point(px(0.), px(0.)));
                                this.synced.accounts_expanded = true;
                                this.refresh_connected_limits();
                                this.open_drawer(window, cx);
                            })),
                    )
                })
                .into_any_element(),
        )
    }

    pub(in crate::app) fn drawer_accounts(&self, t: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let now = sidebar::now_ms();
        let groups = self.provider_groups(&self.session, now);
        let expanded = self.synced.accounts_expanded;
        let total: usize = groups.iter().map(|g| g.accounts.len()).sum();
        let primary = groups
            .iter()
            .find_map(|g| g.primary().and_then(|i| g.accounts.get(i)));
        let shortest = primary
            .or_else(|| (total == 1).then(|| &groups[0].accounts[0]))
            .and_then(|a| a.windows.iter().min_by_key(|w| w.left_pct));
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
                            format!("{} {}% left", w.label, w.left_pct),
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
                            this.refresh_connected_limits();
                        }
                        cx.notify();
                    })),
            )
            .when(expanded, |d| {
                let body = if groups.is_empty() {
                    let note = if self.synced.loading {
                        "Checking live computers for provider limits…"
                    } else if self.synced.sessions.iter().any(|row| row.can_message()) {
                        "No limits reported yet. Keep Jcode running on your computer, then refresh."
                    } else {
                        "No limits reported. Open a cloud workspace or run Jcode on a synced computer, then refresh."
                    };
                    div().child(label(note, t.text_secondary, 11.).whitespace_normal()
                        .id("drawer-limits-note").debug_selector(|| "drawer-limits-note".into())
                        .role(gpui::Role::Label).aria_label(note))
                } else {
                    contents(&groups, now, t, "drawer-account")
                };
                d.child(
                    body
                        .debug_selector(|| "drawer-limits".into())
                        .pb(px(10.)),
                )
            })
            .into_any_element()
    }
}

fn contents(groups: &[Group], now: u64, t: &Theme, scope: &'static str) -> gpui::Div {
    let mut col = div().w_full().min_w_0().flex().flex_col().gap(px(8.));
    let mut index = 0usize;
    for group in groups {
        col = col.child(
            label(group.source.clone(), t.text_secondary, 11.)
                .truncate()
                .pt(px(6.)),
        );
        for (i, account) in group.accounts.iter().enumerate() {
            let marker = if group.active == Some(i) {
                Some("current")
            } else {
                (group.next && i == 0).then_some("next")
            };
            col = col.child(
                marked_account_row(account, marker, now, t)
                    .id((scope, index))
                    .debug_selector(move || format!("{scope}-{index}"))
                    .role(gpui::Role::Label)
                    .aria_label(spoken_account(&group.source, account, marker, now)),
            );
            index += 1;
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

fn quota_note(row: &AccountUsageRow) -> Option<&str> {
    row.error.as_deref().or_else(|| {
        if row.exhausted && !row.windows.iter().any(|w| w.left_pct == 0) {
            Some("Limit reached")
        } else if row.windows.is_empty() && row.banked_resets.is_none() {
            Some("No limits reported")
        } else {
            None
        }
    })
}

fn reset_note(row: &AccountUsageRow, now: u64) -> Option<String> {
    let count = row.banked_resets?;
    let suffix = if count == 1 { "" } else { "s" };
    let expiry = row
        .banked_expires_at_ms
        .map(|ms| format!(" · expires in {}", remaining(now, ms)))
        .unwrap_or_default();
    Some(format!("{count} reset{suffix} available{expiry}"))
}

fn spoken_account(source: &str, row: &AccountUsageRow, marker: Option<&str>, now: u64) -> String {
    use std::fmt::Write;
    let mut text = format!("{source}. {} {}", display_provider(row), row.name);
    if let Some(marker) = marker {
        let _ = write!(text, ", {marker}");
    }
    for window in &row.windows {
        let _ = write!(text, ". {}: {}% left", window.label, window.left_pct);
        if let Some(at) = window.resets_at_ms {
            let _ = write!(text, ", resets in {}", remaining(now, at));
        }
    }
    if let Some(note) = reset_note(row, now) {
        let _ = write!(text, ". {note}");
    }
    if let Some(note) = quota_note(row) {
        let _ = write!(text, ". {note}");
    }
    text
}

pub(super) fn account_row(row: &AccountUsageRow, active: bool, now: u64, t: &Theme) -> gpui::Div {
    marked_account_row(row, active.then_some("current"), now, t)
}

fn marked_account_row(
    row: &AccountUsageRow,
    marker: Option<&'static str>,
    now: u64,
    t: &Theme,
) -> gpui::Div {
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
                .when_some(marker, |d, text| {
                    d.child(label(text, t.ok, 10.).flex_none())
                }),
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
                .flex_wrap()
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
    if let Some(note) = reset_note(row, now) {
        col = col.child(label(note, t.ok, 11.).pl(px(12.)).whitespace_normal());
    }
    col.when_some(quota_note(row), |d, note| {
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
#[path = "provider_accounts_source_tests.rs"]
mod source_tests;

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
    fn compact_home_prefers_current_provider_even_without_limits(cx: &mut TestAppContext) {
        let (view, cx) = mount(cx);
        view.update(cx, |app, _| {
            app.session.phase = ConnectionPhase::Connected;
            app.session.session_id = Some("vm".into());
            app.session.provider_name = Some("OpenAI".into());
            app.session.auth_method = Some("oauth".into());
            app.session.account_masked_email = Some("c***t@example.test".into());
            app.synced
                .replace_sessions(vec![laptop("other", "laptop", true)]);
            let mut groups = app.provider_groups(&app.session, sidebar::now_ms());
            assert_eq!(compact_home(&mut groups), Some(4));
            assert_eq!(groups[0].source, "Cloud VM");
            assert_eq!(groups[0].active, Some(0));
            assert_eq!(groups[0].accounts[0].name, "c***t@example.test");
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
        assert!(cx.debug_bounds("home-login").unwrap().bottom() <= home.top());
        assert!(cx.debug_bounds("local-session-0").is_none());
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
