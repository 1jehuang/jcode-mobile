//! The terminal's Commits layout. Blue is session provenance here, not
//! a synonym for the unpushed count shown separately in the footer.
use super::*;
use jcode_core::git_receipt;

const FONT_SIZE: f32 = 11.5;
const GAP: f32 = 6.;

fn age(now: u64, timestamp: u64) -> String {
    match now.saturating_sub(timestamp) {
        0..60 => "now".into(),
        s @ 60..3600 => format!("{}m", s / 60),
        s @ 3600..86400 => format!("{}h", s / 3600),
        s => format!("{}d", s / 86400),
    }
}

// The Cloud inspection is deliberately repository-only. Attribute its rows
// from this tab's successful tool receipts. This also covers a fresh computer
// receipt before the next desktop Git sample arrives.
fn receipts(session: &SessionState) -> Vec<&str> {
    session
        .transcript
        .iter()
        .rev()
        .flat_map(|entry| &entry.tool_calls)
        .filter(|call| {
            matches!(call.status, ToolStatus::Succeeded)
                && matches!(call.name.as_str(), "bash" | "shell" | "exec_command")
                && call.input.contains("git")
                && call.output.contains("] ")
        })
        .filter(|call| {
            let Ok(input) = serde_json::from_str::<serde_json::Value>(&call.input) else {
                return false;
            };
            input
                .get("command")
                .or_else(|| input.get("cmd"))
                .and_then(|v| v.as_str())
                .is_some_and(git_receipt::creates_commit)
        })
        .flat_map(|call| git_receipt::hashes(&call.output))
        .take(64)
        .collect()
}

struct Row<'a> {
    hash: &'a str,
    subject: &'a str,
    age: String,
    lines: Option<(u32, u32)>,
    session: bool,
}

fn rows<'a>(
    git: &'a GitSummary,
    cloud: Option<&'a GitSnapshot>,
    session: &SessionState,
) -> Vec<Row<'a>> {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let mut rows: Vec<_> = if let Some(commits) = &git.commits {
        commits
            .iter()
            .map(|c| Row {
                hash: &c.hash,
                subject: if c.subject.is_empty() {
                    "Subject hidden"
                } else {
                    &c.subject
                },
                age: age(now, c.timestamp),
                lines: c.added.zip(c.removed),
                session: cloud.is_none() && c.session,
            })
            .collect()
    } else if let Some(snapshot) = cloud {
        snapshot
            .recent_commits
            .lines()
            .filter(|line| !line.trim().is_empty())
            .take(10)
            .map(|line| {
                let (hash, subject, age) = commit_columns(line);
                Row {
                    hash,
                    subject,
                    age: compact_age(age),
                    lines: None,
                    session: false,
                }
            })
            .collect()
    } else {
        // Older computers share only HEAD. Never substitute another machine's
        // history or imply an empty repository when it was not sampled.
        git.head
            .iter()
            .map(|hash| Row {
                hash,
                subject: "HEAD · history unavailable",
                age: String::new(),
                lines: None,
                session: false,
            })
            .collect()
    };
    for hash in receipts(session) {
        let mut matching = rows
            .iter_mut()
            .filter(|row| git_receipt::matches(hash, row.hash));
        if let Some(row) = matching.next()
            && matching.next().is_none()
        {
            row.session = true;
        }
    }
    rows
}

fn dot() -> gpui::Div {
    div()
        .size(px(7.))
        .flex_none()
        .rounded_full()
        .bg(local_color())
}

impl MobileApp {
    pub(super) fn render_git_commits(
        &self,
        git: &GitSummary,
        cloud: Option<&GitSnapshot>,
        t: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let commits = rows(git, cloud, &self.session);
        let mut section = div()
            .debug_selector(|| "git-commits".into())
            .w_full()
            .flex_none()
            .flex()
            .flex_col()
            .px(px(12.))
            .pt(px(6.));
        if commits.is_empty() {
            let empty = if cloud.is_some() || git.commits.is_some() {
                "No commits yet"
            } else {
                "Commit history unavailable"
            };
            return section
                .child(label(empty, t.text_secondary, 12.).py(px(10.)))
                .into_any_element();
        }
        // Size shared numeric columns to the actual values. Stats go first,
        // then age, before taking room away from the subject on a narrow phone.
        let available = (self.content_width() - 16.).min(420.) - 24.;
        let cell = f32::from(crate::system::fs(FONT_SIZE)) * 0.6;
        let subject_room = available - 8. - 2. * GAP - f32::from(mono_width(7, FONT_SIZE));
        let max_digits = |select: fn((u32, u32)) -> u32| {
            commits
                .iter()
                .filter_map(|c| c.lines)
                .map(|counts| select(counts).to_string().len() + 1)
                .max()
                .unwrap_or(0)
        };
        let plus = max_digits(|(a, _)| a);
        let minus = max_digits(|(_, r)| r);
        let ages = commits.iter().map(|c| c.age.len()).max().unwrap_or(0);
        let width = |n| f32::from(mono_width(n, FONT_SIZE)) + GAP;
        let show_age = ages > 0 && subject_room >= cell * 12. + width(ages);
        let show_lines =
            plus > 0 && subject_room >= cell * 22. + width(plus) + width(minus) + width(ages);
        let gold = if crate::system::is_light() {
            rgb8(135, 89, 22)
        } else {
            rgb8(211, 177, 99)
        };
        let (green, _, red) = t.metric_colors();
        let field = |text: String, cells, color| {
            label(text, color, FONT_SIZE)
                .flex_none()
                .w(mono_width(cells, FONT_SIZE))
                .text_right()
        };
        let shown = if self.git_info.show_all_commits {
            commits.len()
        } else {
            FOLD
        };
        for (i, row) in commits.iter().take(shown).enumerate() {
            let hash = row.hash.chars().take(7).collect::<String>();
            let marker = div()
                .w(px(8.))
                .flex_none()
                .flex()
                .justify_center()
                .when(row.session, |d| {
                    d.child(dot().debug_selector(move || format!("git-session-dot-{i}")))
                });
            let title = label(
                row.subject.to_owned(),
                if row.session {
                    t.text_strong
                } else {
                    t.text_secondary
                },
                FONT_SIZE,
            )
            .debug_selector(move || format!("git-subject-{i}"))
            .flex_1()
            .min_w_0()
            .truncate();
            let (add, del) = row
                .lines
                .map(|(a, r)| (format!("+{a}"), format!("−{r}")))
                .unwrap_or_default();
            section = section.child(
                git_row()
                    .debug_selector(move || format!("git-commit-{i}"))
                    .flex_none()
                    .h(px(row_height()))
                    .gap(px(GAP))
                    .whitespace_nowrap()
                    .overflow_hidden()
                    .child(marker)
                    .child(
                        label(hash, gold, FONT_SIZE)
                            .flex_none()
                            .w(mono_width(7, FONT_SIZE)),
                    )
                    .child(title)
                    .when(show_lines, |d| {
                        d.child(
                            field(add, plus, green)
                                .debug_selector(move || format!("git-added-{i}")),
                        )
                        .child(field(del, minus, red))
                    })
                    .when(show_age, |d| {
                        d.child(
                            field(row.age.clone(), ages, t.text_muted)
                                .debug_selector(move || format!("git-age-{i}")),
                        )
                    }),
            );
        }
        // Keep the two meanings visible independently. Never claim 'all
        // pushed' on a repository that may not even have an upstream.
        let marked = commits.iter().filter(|c| c.session).count();
        if marked != 0 || git.ahead != 0 {
            // Keep the dot with its label. When Dynamic Type makes both
            // counts too wide, wrap a whole label instead of clipping both.
            let session = format!("{marked} this session");
            let upstream = format!("↑{} unpushed", git.ahead);
            let chars = session.len() + upstream.chars().count();
            let compact = git.ahead > 0 && f32::from(mono_width(chars, 10.5)) + 36. > available;
            section = section.child(
                git_row()
                    .mt(px(5.))
                    .min_h(px(row_height()))
                    .flex_none()
                    .flex_wrap()
                    .justify_between()
                    .when(marked != 0, |d| {
                        let text = if compact {
                            format!("Session {marked}")
                        } else {
                            session
                        };
                        d.child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(6.))
                                .max_w_full()
                                .child(dot())
                                .child(
                                    label(text, local_color(), 10.5)
                                        .min_w_0()
                                        .truncate()
                                        .debug_selector(|| "git-session-count".into()),
                                ),
                        )
                    })
                    .when(git.ahead > 0, |d| {
                        d.child(
                            label(upstream, t.text_muted, 10.5)
                                .max_w_full()
                                .truncate()
                                .debug_selector(|| "git-unpushed".into()),
                        )
                    }),
            );
        }
        if commits.len() > FOLD {
            let text = if self.git_info.show_all_commits {
                "Show fewer ▴".into()
            } else {
                format!("+{} more ▾", commits.len() - FOLD)
            };
            section = section.child(
                git_row()
                    .id("git-more-commits")
                    .debug_selector(|| "git-more-commits".into())
                    .a11y_button("Toggle all recent commits")
                    .h(px(44.))
                    .cursor_pointer()
                    .child(label(text, t.text_secondary, 11.5))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.git_info.show_all_commits = !this.git_info.show_all_commits;
                        cx.notify();
                    })),
            );
        }
        section.into_any_element()
    }
}
