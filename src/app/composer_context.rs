//! Session facts around the editor. The runtime doing inference and the machine
//! executing tools are independent. Never use the phone's sign-in as a route.
use super::session_facts::{Ink, Location, Machine, Runtime, clean};
use super::*;
use crate::ink_border::Icon;
use crate::labels::{pretty_model, pretty_provider};
use jcode_mobile_core::SessionApiCost;
use jcode_mobile_core::mobile_sync::SyncedSession;

#[derive(Debug, PartialEq)]
struct Labels<'a> {
    runtime: Option<Runtime>,
    machine: Machine<'a>,
    repo: String,
    model: String,
    provider: String,
    method: Option<&'static str>,
}

fn method_label(method: Option<&str>) -> Option<&'static str> {
    match method {
        Some("api_key") => Some("API key"),
        Some("oauth") => Some("OAuth"),
        _ => None,
    }
}

fn provider_label(name: Option<&str>) -> String {
    // Some runtimes identify themselves as the provider. Never display an
    // endpoint, credential-qualified route, account label or raw fallback.
    let name = pretty_provider(name.unwrap_or_default());
    match name.as_str() {
        "OpenAI" | "Anthropic" | "Gemini" | "Copilot" | "OpenRouter" | "Antigravity"
        | "Cursor" | "Bedrock" | "xAI" | "Jcode" => name,
        _ => String::new(),
    }
}

fn cloud_method(session: &SessionState) -> Option<&'static str> {
    if session.phase != ConnectionPhase::Connected || clean(session.session_id.as_deref()).is_none() {
        return None;
    }
    let route = session.serving_route.as_ref();
    if session.cloud_workspace() == Workspace::Execution {
        // Only the direct adapter knows whether a selection is still current.
        // A model-only receipt can invalidate it, even on the same provider.
        let route = route?;
        return method_label(route.auth_method.or(route.selected_auth_method));
    }
    if let Some(route) = route {
        if route.auth_method.is_some() {
            return method_label(route.auth_method);
        }
        // A VM poll can omit auth. Keep an explicit RuntimeInfo/ModelInfo
        // method only if both identities agree, never from a picker choice.
        let model = clean(route.model.as_deref())?;
        let provider = route.provider?;
        if session.model_name.as_deref() != Some(model)
            || !provider.eq_ignore_ascii_case(clean(session.provider_name.as_deref())?)
            || provider_label(Some(provider)).is_empty()
        {
            return None;
        }
    }
    method_label(session.auth_method.as_deref())
}

fn api_cost(session: &SessionState, computer: Option<&SyncedSession>) -> Option<SessionApiCost> {
    let sid = session.session_id.as_deref()?;
    if sid.is_empty() || session.phase != ConnectionPhase::Connected || session.computer_draft.is_some() {
        return None;
    }
    if let Some(row) = computer {
        let c = row.context.as_ref().filter(|_| row.can_message() && row.session_id == sid)?;
        return c.session_api_cost.filter(|_| c.auth_method.as_deref() == Some("api_key"));
    }
    let route = session.serving_route.as_ref()?;
    route.session_api_cost.filter(|_| route.auth_method == Some("api_key"))
}

struct CostLabel {
    text: String,
    detail: String,
    width: f32,
    size: f32,
}

impl CostLabel {
    fn new(cost: SessionApiCost, em: f32, available: f32) -> Self {
        let n = cost.nanos;
        // Keep small changes visible and never round positive spend to zero.
        let amount = match n {
            0 => "$0.00".into(),
            1..1_000_000 => "<$0.001".into(),
            1_000_000..100_000_000 => format!("~${:.3}", n as f64 / 1e9),
            100_000_000..1_000_000_000_000 => format!("~${:.2}", n as f64 / 1e9),
            1_000_000_000_000..1_000_000_000_000_000 => format!("~${:.1}k", n as f64 / 1e12),
            1_000_000_000_000_000..1_000_000_000_000_000_000 => format!("~${:.1}M", n as f64 / 1e15),
            _ => format!("~${:.1}B", n as f64 / 1e18),
        };
        let text = if cost.partial { format!("{amount}+") } else { amount };
        let digits = format!("{:09}", n % 1_000_000_000);
        let cents = &digits[..digits.trim_end_matches('0').len().max(2)];
        let coverage = if cost.partial { " (partial, priced calls only)" } else { "" };
        let detail = format!("Estimated API cost this session: ${}.{cents}{coverage}", n / 1_000_000_000);
        // Don't truncate a dollar amount into a different number, even at
        // accessibility sizes. The tap/VoiceOver description stays exact.
        let advance = text.len() as f32 * 0.6;
        let size = em.min((available * 0.45 - 3.).max(1.) / advance);
        let width = (size * advance).ceil() + 3.;
        Self { text, detail, width, size }
    }
}

impl<'a> Labels<'a> {
    fn for_session(session: &'a SessionState, computer: Option<&'a SyncedSession>) -> Self {
        if let Some(host) = session.computer_draft.as_deref() {
            // Only the choice itself is known. The host hasn't reported an
            // executor, model, branch or actual working directory yet.
            return Self {
                runtime: None,
                machine: Machine::Named(host),
                repo: session.selected_repo.clone().unwrap_or_default(),
                model: String::new(),
                provider: String::new(),
                method: None,
            };
        }
        if let Some(row) = computer {
            let live = row.context.as_ref().filter(|_| {
                row.can_message() && !row.session_id.trim().is_empty()
                    && session.session_id.as_ref() == Some(&row.session_id)
                    && matches!(session.phase, ConnectionPhase::Connected | ConnectionPhase::Provisioning { .. })
            });
            let place = Location::computer(row);
            let model = clean(live.and_then(|c| c.model.as_deref()))
                .or_else(|| clean(row.model.as_deref()));
            return Self {
                runtime: place.runtime,
                machine: place.machine,
                repo: place.repo.unwrap_or_else(|| "No folder".into()),
                model: model.map_or_else(|| "Model".into(), |name| pretty_model(Some(name))),
                provider: provider_label(live.and_then(|c| c.provider.as_deref())),
                method: method_label(live.and_then(|c| c.auth_method.as_deref())),
            };
        }
        let place = Location::cloud(
            session.cloud_workspace(),
            session
                .repo_root
                .as_deref()
                .or(session.working_dir.as_deref()),
            session.sandbox_active(),
        );
        let route = session.serving_route.as_ref();
        let model = route.and_then(|r| r.model.as_deref()).or(session.model_name.as_deref());
        let provider = route.and_then(|r| r.provider).or(session.provider_name.as_deref());
        Self {
            runtime: place.runtime,
            machine: place.machine,
            repo: place.repo.unwrap_or_else(|| "Choose folder".into()),
            model: pretty_model(clean(model)),
            provider: provider_label(provider),
            method: cloud_method(session),
        }
    }
}

pub(super) const FONT_SIZE: f32 = 10.5;
const SENDS_TO_CLOUD: &str = "Sends to Cloud";
const CLOUD_DETAIL: &str = "Synced history. This session isn’t accepting messages on the computer. Sending continues in Cloud.";

pub(super) fn line_height() -> f32 {
    (f32::from(crate::system::fs(FONT_SIZE)) * 1.3 + 7.).max(22.)
}

// Drop expired metadata even on an idle screen. Coalesce sub-frame clock
// differences. This never requests a refresh or wakes a parked workspace.
pub(super) fn expire_at(
    key: &'static str,
    now: u64,
    deadline: u64,
    window: &mut Window,
    cx: &mut Context<MobileApp>,
) {
    let next = deadline.div_ceil(100) * 100;
    window.use_keyed_state((key, next), cx, |_, cx| {
        cx.spawn(async move |clock, cx| {
            cx.background_executor().timer(Duration::from_millis(next - now)).await;
            let _ = clock.update(cx, |_, cx| cx.notify());
        })
    });
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum RuntimeMark {
    Cloud,
    Text(&'static str),
}

/// Only shorten the painted text. VoiceOver and taps still identify the
/// runtime, execution machine and authentication method, never an email.
struct Line<'a> {
    runtime: Option<RuntimeMark>,
    machine: &'a str,
    model: &'a str,
    method: &'static str,
    effort: Option<&'a str>,
}

impl<'a> Line<'a> {
    fn fit(
        facts: &'a Labels<'_>,
        failover: bool,
        show_route: bool,
        method: Option<&'static str>,
        effort: Option<&'a str>,
        cells: usize,
    ) -> Self {
        let mut line = Self {
            runtime: if failover {
                Some(RuntimeMark::Text(SENDS_TO_CLOUD))
            } else {
                facts.runtime.map(|rt| match rt {
                    Runtime::Serverless => RuntimeMark::Cloud,
                    _ => RuntimeMark::Text(rt.label()),
                })
            },
            machine: match facts.machine {
                Machine::Empty | Machine::Sandbox => "",
                machine => machine.label(),
            },
            model: if show_route { &facts.model } else { "" },
            method: method.unwrap_or_default(),
            effort,
        };
        // As in the TUI, step down one fact at a time. Reserve useful prefixes
        // for unbounded fields, not the entire width of a custom model or host.
        let len = |s: &str| s.chars().take(14).count();
        // Allow two extra cells for rounding and minimum hit widths so
        // the method compacts before it squeezes both the host and model.
        let fixed = 3 + 2;
        let crowded = |l: &Self| {
            fixed + len(l.model)
                + len(l.machine)
                + l.runtime.map_or(0, |rt| match rt {
                    RuntimeMark::Cloud => 3,
                    RuntimeMark::Text(name) => len(name),
                })
                + len(l.method)
                + l.effort.map_or(0, len)
                > cells
        };
        if crowded(&line) && line.model == "Choose model" {
            line.model = "Model";
        }
        if crowded(&line) && line.method == "API key" {
            line.method = "API";
        }
        if crowded(&line) {
            line.effort = effort.map(|e| match e {
                "medium" => "med",
                "minimal" => "min",
                "xhigh" => "xh",
                other => other,
            });
        }
        if crowded(&line) {
            line.machine = match facts.machine {
                Machine::CloudVm => "VM",
                Machine::Named("Jcode Cloud") => "Cloud",
                _ => "",
            };
        }
        if crowded(&line) {
            line.effort = line.effort.map(|e| match e {
                "low" => "L",
                "med" => "M",
                "high" => "H",
                other => other,
            });
        }
        line
    }
}

impl MobileApp {
    /// The repository above the editor and the single status line below it
    /// always describe the same tab, including during swipe previews.
    pub(super) fn render_composer_context(
        &self,
        session: &SessionState,
        computer: Option<&SyncedSession>,
        preview_tab: Option<u64>,
        failover: bool,
        hosted: bool,
        problem: Option<connection_feedback::Notice>,
        show_repository: bool,
        t: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> (gpui::Div, gpui::Stateful<gpui::Div>) {
        let preview = preview_tab.is_some();
        let environments = self.composer_environments(session, computer, preview_tab, window, cx);
        let mut facts = Labels::for_session(session, computer);
        if hosted {
            facts.runtime = Some(Runtime::Serverless);
            facts.machine = Machine::Empty;
            facts.provider = provider_label(session.provider_name.as_deref());
        }
        // Even an explicit [] supersedes both the old executor and publisher
        // name. Only a nonempty activity strip takes the frame's place.
        if environments.is_some() {
            facts.machine = Machine::Empty;
        }
        let activity = environments.filter(|rows| !rows.is_empty());
        let ink = Ink::new(t, facts.runtime);
        let pending = session.computer_draft.is_some();
        let cloud = computer.is_none() && !pending;
        // JetBrains Mono advances by 0.6em. Use the chat column, not the
        // whole iPad, and exclude the editor's 12pt insets on either side.
        let em = f32::from(crate::system::fs(FONT_SIZE));
        let cell = em * 0.6;
        let gap = cell.clamp(4., 6.);
        let total = (self.content_width() - 24.).max(0.);
        // The keyboard can leave room for only the editor, a photo and
        // metadata. In that case use the space vacated by the model controls
        // rather than pushing the attachment or input under the keyboard.
        let mut badge = problem.map(|p| p.render_pill(self, total - 118., preview, t, cx));
        let lower_badge = if !show_repository || (!preview && self.attach.menu) { badge.take() } else { None };
        let available = total - lower_badge.as_ref().map_or(0., |(w, _)| w + gap);
        let cost = api_cost(session, computer).filter(|_| !hosted).map(|c| CostLabel::new(c, em, available));
        let cost_room = cost.as_ref().map_or(0., |c| c.width + gap);
        // A reported device takes the machine slot, not a second row. Leave
        // space for a short name and state before compacting the route. The
        // cloud mark already identifies Serverless, as on a chat without tools.
        let cloud_width = (em * 1.6).clamp(20., 32.);
        let pair_room = (available - cost_room - cloud_width - 2. * gap).max(0.);
        let activity_min = activity.map_or(0., |_| composer_environments::compact_width(em, pair_room));
        let saved = facts.runtime == Some(Runtime::Synced);
        let room = (available - cost_room - activity_min) / cell
            - if failover {
                SENDS_TO_CLOUD.len() as f32
            } else {
                0.
            };
        // The last-used model is optional on a saved chat. At accessibility
        // sizes prefer the destination to several ellipses.
        let show_route = !pending && !hosted && !self.keyboard_up && (!saved || (room >= 20. && facts.model != "Model"));
        let show_machine = activity.is_none() && (!failover || room >= 8.);
        // At the largest sizes keep one useful model target rather than
        // squeezing the model and method into two separate ellipses.
        let combined = show_route && activity.is_some() && pair_room - activity_min < 7. * cell + gap;
        let method = facts.method.filter(|_| show_route && !saved && !combined);
        let show_provider = (show_route || hosted && !self.keyboard_up)
            && !saved && !facts.provider.is_empty() && room >= 25.;
        let effort = session.serving_route.as_ref().and_then(|r| r.reasoning_effort.as_deref())
            .or_else(|| clean(session.reasoning_effort.as_deref()))
            .filter(|_| show_route && cloud && session.model_name.is_some());
        let show_effort = effort.is_some() && !combined && (cost.is_none() || room >= 23.);
        let fields = usize::from(show_machine)
            + usize::from(show_route)
            + usize::from(show_provider)
            + usize::from(method.is_some())
            + usize::from(show_effort);
        let gaps = (fields + usize::from(activity.is_some()) + usize::from(facts.runtime.is_some() || failover)).saturating_sub(1);
        let width = (available - cost_room - gap * gaps as f32).max(0.);
        let line = Line::fit(
            &facts,
            failover,
            show_route,
            method,
            effort.filter(|_| show_effort),
            (((width - activity_min) / cell) as usize).saturating_sub(if show_provider { facts.provider.len() } else { 0 }),
        );
        // Leave the destination intact. In extreme widths even minimum tap
        // widths must yield, rather than pushing a neighbor off the screen.
        let remaining = width - line.runtime.map_or(0., |rt| match rt {
            RuntimeMark::Cloud => cloud_width,
            RuntimeMark::Text(text) => (text.len() as f32 * cell).ceil() + 2.,
        });
        let text_width = |s: &str| (s.chars().take(24).count() as f32 * cell).ceil();
        let route_width = text_width(line.model) + text_width(line.method)
            + line.effort.map_or(0., |s| text_width(s).max(20.))
            + if show_provider { text_width(&facts.provider) } else { 0. };
        let (activity, activity_width) = if let Some(rows) = activity {
            // Page within the actual space left by this tab's route. Reserve
            // a usable target for each control even at large text sizes.
            let budget = (remaining - route_width).max(activity_min)
                .min((remaining - 18. * fields as f32).max(0.)).floor();
            let (strip, used) = self.render_environments(rows, preview, budget, t, window, cx);
            (Some(strip), used)
        } else { (None, 0.) };
        let remaining = remaining - activity_width;
        let share = (remaining / fields.max(1) as f32).max(0.);
        // Don't paint or reserve a second cloud beside the runtime mark.
        let icon = facts.machine.icon();
        let machine_icon = (icon != Icon::Svg("icons/cloud.svg") || line.machine.is_empty()
            || line.runtime != Some(RuntimeMark::Cloud)).then_some(icon);
        let machine_width = if !show_machine { 0. } else if line.machine.is_empty() {
            cloud_width.max(24.)
        } else {
            text_width(line.machine) + machine_icon.map_or(0., |_| em * 1.3 + 3.)
        };
        // Usage is opportunistic. Never squeeze the destination, the model
        // picker or a dollar amount to fit a percentage.
        let usage = if hosted || pending { None } else {
            let spare = remaining - machine_width - route_width - gap;
            self.render_composer_usage(session, preview_tab, spare, t, window, cx)
        };
        let (inline_usage, usage_detail) = usage.map_or((None, None), |u| (u.inline, Some(u.detail)));
        let usage_visible = inline_usage.is_some();
        let usage_target = if line.runtime.is_some() { "pill-runtime" } else { "pill-machine" };
        // Git owns only the space after the path. Leave it most of the row
        // even for long paths, and give the folder the whole row without Git.
        // The metadata row below the input still gets the full width.
        let repo_room = if !preview && self.attach.menu {
            (total - attachments::ACTIONS_WIDTH - attachments::ACTION_GAP).max(0.)
        } else {
            total
        };
        // Preserve both the folder and Git buttons even at 1.6x text. A
        // warning shares this row rather than covering a pinned prompt.
        let repo_room = repo_room - badge.as_ref().map_or(0., |(width, _)| width + gap);
        let repo_width = (text_width(&facts.repo) + 18.)
            .max(64.)
            .min((repo_room * 0.4).floor());
        let git = if preview || hosted || pending {
            None
        } else {
            self.render_git_summary(repo_room - repo_width - gap, t, cx)
        };
        let selector = |id: &str| {
            if preview {
                format!("preview-{id}")
            } else {
                id.to_owned()
            }
        };
        let pill = |id: &'static str,
                    kind: &'static str,
                    full: &str,
                    text: &str,
                    min_width: f32,
                    icon: Option<Icon>| {
            let destination = id == "pill-runtime" && failover;
            let detail = if destination {
                CLOUD_DETAIL.to_owned()
            } else if id == "pill-cost" || (id == "pill-machine" && facts.machine == Machine::Empty) {
                full.to_owned()
            } else if id == "pill-model" && combined {
                let mut detail = format!("Model: {full}");
                if let Some(method) = facts.method { detail.push_str(&format!(". Authentication: {method}")); }
                if let Some(effort) = effort { detail.push_str(&format!(". Reasoning: {effort}")); }
                detail
            } else {
                format!("{kind}: {full}")
            };
            let color = match id {
                "pill-runtime" if destination => t.warning,
                "pill-runtime" => ink.runtime,
                "pill-machine" if facts.machine == Machine::Empty => t.text_secondary,
                "pill-machine" => ink.machine,
                "location" | "pending-location" => ink.repo,
                "pill-model" => ink.model,
                "pill-cost" => t.text_strong,
                _ => t.text_secondary,
            };
            let interactive = cloud && matches!(id, "location" | "pill-model" | "pill-provider" | "pill-account");
            let min_width = min_width.min(text_width(text).max(24.));
            div()
                .id(id)
                .debug_selector(|| selector(id))
                .flex()
                .items_center()
                .justify_center()
                .gap(px(3.))
                .h(px(line_height()))
                .min_w(px(min_width.min(share)))
                .when(id == "pill-runtime", |d| d.flex_none())
                .whitespace_nowrap()
                .overflow_hidden()
                .when_some(icon, |d, icon| {
                    if let Icon::Kernel { .. } = icon {
                        let side = cloud_width.min(line_height() - 2.).min(share);
                        return d.child(crate::ink_border::ink_icon(icon, side, side, color));
                    }
                    let w = if id == "pill-runtime" { cloud_width } else { em * 1.3 };
                    d.child(crate::ink_border::ink_icon(icon, w, w / 1.5, color))
                })
                .when(!text.is_empty(), |d| {
                    d.child(
                        label(text.to_owned(), color, FONT_SIZE)
                            .min_w_0()
                            .truncate()
                            .when_some(cost.as_ref().filter(|_| id == "pill-cost"), |d, c| d.text_size(px(c.size)))
                            .when(destination || id == "pill-model", |d| {
                                d.font_weight(gpui::FontWeight::BOLD)
                            })
                            .when(destination, |d| {
                                // A photo and the keyboard can put the outage
                                // clock on this same line. Fit the full route
                                // rather than clipping either label at the edge.
                                let cells = SENDS_TO_CLOUD.len() as f32 * 0.6;
                                let size = em.min((available - 4.) / cells);
                                d.text_size(px(size.max(10.)))
                                    .debug_selector(|| selector("composer-sends-to-cloud"))
                            }),
                    )
                })
                .when(!preview && pending, |d| d.role(gpui::Role::Label).aria_label(detail.clone()))
                .when(!preview && !pending, |d| {
                    // A tap always reveals full counts. When there's no space
                    // for a usage label, speak them on this target instead.
                    let full = match &usage_detail {
                        Some(usage) if id == usage_target => format!("{detail}. {usage}"),
                        _ => detail.clone(),
                    };
                    d.cursor_pointer()
                        .a11y_button(if usage_visible { detail } else { full.clone() })
                        .when(self.keyboard_up && (id == "pill-cost" || id == usage_target && usage_detail.is_some()), |d| {
                            d.on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        })
                        .on_click(cx.listener(move |this, _, window, cx| {
                            if !interactive {
                                this.toast(&full);
                            } else if id == "location" {
                                this.open_dir_picker(window, cx);
                            } else {
                                window.blur(cx);
                                if !this.model_picker {
                                    haptics::play(Haptic::Light);
                                }
                                this.model_picker = true;
                            }
                            cx.notify();
                        }))
                })
        };
        let repository = div()
            .w_full()
            .min_w_0()
            .flex_none()
            .flex()
            .items_center()
            .gap(px(gap))
            // Home and Fork do not know a checkout yet. Don't announce
            // a blank "Selected folder" or reserve a row for it.
            .when(!pending || !facts.repo.is_empty(), |d| d.child(
                pill(
                    if pending { "pending-location" } else { "location" },
                    if pending { "Selected folder" } else { "Repository or directory" },
                    &facts.repo,
                    &facts.repo,
                    0.,
                    None,
                )
                .h(px(git_info::summary_height()))
                .px(px(8.))
                .justify_start()
                .when(git.is_some(), |d| d.w(px(repo_width)).flex_none())
                .when(git.is_none(), |d| d.flex_1()),
            ))
            .children(git)
            .children(badge.map(|(_, pill)| pill));
        let metadata = div()
            .id("chat-metadata")
            .debug_selector(|| selector("chat-metadata"))
            .w_full()
            .min_w_0()
            .h(px(line_height()))
            .flex_none()
            .flex()
            .items_center()
            .justify_start()
            .gap(px(gap))
            .overflow_hidden()
            .when_some(line.runtime, |d, mark| {
                let (full, text, icon) = match mark {
                    RuntimeMark::Cloud => (Runtime::Serverless.label(), "", Some(Icon::Svg("icons/cloud.svg"))),
                    RuntimeMark::Text(name) => (name, name, None),
                };
                d.child(pill("pill-runtime", "Runtime", full, text, 0., icon))
            })
            .children(activity)
            .when(show_machine, |d| {
                d.child(pill(
                    "pill-machine",
                    if pending {
                        "Target computer"
                    } else if saved {
                        "Source computer"
                    } else {
                        "Execution machine"
                    },
                    facts.machine.label(),
                    line.machine,
                    24.,
                    machine_icon,
                ))
            })
            .children(inline_usage)
            .when(show_route, |d| {
                d.child(pill(
                    "pill-model",
                    if saved { "Last model" } else { "Model" },
                    &facts.model,
                    line.model,
                    50.,
                    None,
                ).ml_auto())
                .when_some(line.effort, |d, e| {
                    d.child(pill(
                        "pill-effort",
                        "Reasoning",
                        effort.unwrap_or(e),
                        e,
                        20.,
                        None,
                    ))
                })
            })
            .when(show_provider, |d| {
                d.child(pill("pill-provider", "Provider", &facts.provider, &facts.provider, 40., None)
                    .when(hosted, |p| p.ml_auto()))
            })
            .when_some(method, |d, method| {
                d.child(pill(
                    "pill-account",
                    "Authentication",
                    method,
                    line.method,
                    (5. * cell).ceil().max(32.),
                    None,
                ))
            })
            .when_some(cost.as_ref(), |d, c| {
                d.child(pill("pill-cost", "", &c.detail, &c.text, 0., None)
                    .flex_none().w(px(c.width))
                    .when(!show_route, |p| p.ml_auto()))
            })
            .children(lower_badge.map(|(_, pill)| pill));
        (repository, metadata)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::navigation_coverage::{draw, mount, tap};
    use gpui::{TestAppContext, VisualTestContext};
    use jcode_mobile_core::ServingRoute;
    use serde_json::json;

    fn row() -> SyncedSession {
        serde_json::from_value(json!({
            "session_id":"desk", "source":"local", "host":"XPS14", "live":true,
            "cwd":"/projects/widgets/crates/core", "model":"old-model",
            "context":{"runtime":"serverless", "execution_machine":"buildbox",
                       "repo":"widgets", "model":"claude-opus-5-5", "auth_method":"oauth",
                       "account_masked_email":"w***k@example.com"}
        }))
        .unwrap()
    }

    #[test]
    fn computer_route_and_executor_are_independent_and_never_use_the_phone_account() {
        let mut session = SessionState::default();
        session.session_id = Some("desk".into());
        session.phase = ConnectionPhase::Connected;
        session.auth_method = Some("api_key".into());
        session.account_label = Some("unrelated".into());
        session.account_masked_email = Some("x***y@other.example".into());
        let mut computer = row();
        assert_eq!(
            Labels::for_session(&session, Some(&computer)),
            Labels {
                runtime: Some(Runtime::Serverless),
                machine: Machine::Named("buildbox"),
                repo: "/widgets".into(),
                model: "Opus 5.5".into(),
                provider: String::new(),
                method: Some("OAuth")
            }
        );
        let context = computer.context.as_mut().unwrap();
        context.runtime = Some("local".into());
        context.execution_machine = None;
        context.auth_method = Some("api_key".into());
        let facts = Labels::for_session(&session, Some(&computer));
        assert_eq!(facts.machine, Machine::Named("XPS14"));
        assert_eq!(facts.runtime, Some(Runtime::Local));
        assert_eq!(facts.method, Some("API key"));
        session.session_id = Some("another-tab".into());
        assert_eq!(Labels::for_session(&session, Some(&computer)).method, None);
        session.session_id = Some("desk".into());
        session.phase = ConnectionPhase::Disconnected;
        assert_eq!(Labels::for_session(&session, Some(&computer)).method, None);
        session.phase = ConnectionPhase::Connected;
        computer.context.as_mut().unwrap().auth_method = None;
        assert_eq!(Labels::for_session(&session, Some(&computer)).method, None);
        computer.context.as_mut().unwrap().auth_method = Some("oauth".into());
        computer.live = false;
        let facts = Labels::for_session(&session, Some(&computer));
        assert_eq!(facts.runtime, Some(Runtime::Synced));
        assert_eq!(facts.method, None);
        let old: SyncedSession =
            serde_json::from_value(json!({"session_id":"old", "source":"local", "live":true,
            "model":"gpt-5.1", "cwd":"/src/other/", "context":{"runtime":5}}))
            .unwrap();
        session.session_id = Some("old".into());
        let facts = Labels::for_session(&session, Some(&old));
        assert_eq!(facts.runtime, None);
        assert_eq!(facts.repo, "/other");
        assert_eq!(facts.model, "GPT-5.1");
        assert_eq!(facts.method, None);
    }

    #[test]
    fn cloud_repo_is_scoped_to_its_inspected_directory() {
        let mut s = SessionState::default();
        s.phase = ConnectionPhase::Connected;
        s.session_id = Some("vm".into());
        s.working_dir = Some("/home/ec2-user/project/src".into());
        s.repo_root = Some("/home/ec2-user/project".into());
        s.auth_method = Some("oauth".into());
        s.account_masked_email = Some("unmasked@example.com".into());
        assert_eq!(Labels::for_session(&s, None).repo, "/project");
        assert_eq!(Labels::for_session(&s, None).method, Some("OAuth"));
        s.repo_root = None;
        s.working_dir = Some("/home/ec2-user/next/".into());
        assert_eq!(Labels::for_session(&s, None).repo, "/next");
    }

    #[test]
    fn sparse_vm_poll_requires_the_same_provider_model_and_explicit_method() {
        let mut session = SessionState::default();
        session.session_id = Some("vm".into());
        session.phase = ConnectionPhase::Connected;
        let identity = |id: &str, auth: Option<&str>| ConnectionOutput::Event(jcode_mobile_core::ApiEvent::ModelInfo {
            session_id: id.into(), provider: Some("OpenAI".into()), model: Some("gpt-5.1".into()),
            auth_method: auth.map(str::to_owned), reasoning_effort: None,
            account_label: Some("work".into()), account_masked_email: Some("a***b@example.test".into()),
        });
        let poll = |provider, model: Option<&str>| ConnectionOutput::ServingRoute {
            session_id: "vm".into(),
            route: ServingRoute {
                provider, model: model.map(str::to_owned),
                session_api_cost: Some(SessionApiCost { nanos: 800, partial: false }),
                ..Default::default()
            },
        };
        for (auth, expected) in [(Some("oauth"), Some("OAuth")), (Some("api_key"), Some("API key")),
            (Some("private"), None), (None, None)] {
            session.apply(identity("vm", auth));
            session.apply(identity("other", Some("oauth")));
            session.apply(poll(Some("openai"), Some("gpt-5.1")));
            assert_eq!(cloud_method(&session), expected);
            assert_eq!(api_cost(&session, None), None);
            for (provider, model) in [(Some("anthropic"), Some("gpt-5.1")), (Some("openai"), Some("gpt-5.2")),
                (None, Some("gpt-5.1")), (Some("openai"), None)] {
                session.apply(poll(provider, model));
                assert_eq!(cloud_method(&session), None);
            }
        }
        session.apply(identity("vm", Some("oauth")));
        assert_eq!(cloud_method(&session), Some("OAuth"));
        session.apply(ConnectionOutput::Phase(ConnectionPhase::Reconnecting { attempt: 1 }));
        assert_eq!(cloud_method(&session), None);
    }

    #[test]
    fn footer_keeps_auth_method_without_an_address_or_abbreviating_the_destination() {
        let computer = row();
        let mut session = SessionState::default();
        session.session_id = Some(computer.session_id.clone());
        session.phase = ConnectionPhase::Connected;
        let facts = Labels::for_session(&session, Some(&computer));
        let full = Line::fit(&facts, false, true, facts.method, None, 90);
        assert_eq!(full.method, "OAuth");
        assert_eq!(full.machine, "buildbox");
        assert_eq!(full.runtime, Some(RuntimeMark::Cloud));
        let tight = Line::fit(&facts, false, true, facts.method, None, 25);
        assert_eq!(tight.method, "OAuth");
        assert_eq!(tight.machine, ""); // retain only the laptop icon
        assert_eq!(tight.runtime, Some(RuntimeMark::Cloud));
        for cells in [18, 32, 90] {
            let sending = Line::fit(&facts, true, false, None, None, cells);
            assert_eq!(sending.runtime, Some(RuntimeMark::Text("Sends to Cloud")));
            assert!(sending.method.is_empty());
        }
    }

    fn resize(view: &Entity<MobileApp>, cx: &mut VisualTestContext, width: f32) {
        cx.simulate_resize(gpui::size(px(width), px(768.)));
        view.update(cx, |app, cx| {
            app.device = Some((width, 768.));
            cx.notify();
        });
        draw(cx);
    }

    fn assert_line(cx: &mut VisualTestContext, ids: &[&'static str]) {
        let meta = cx.debug_bounds("chat-metadata").unwrap();
        assert!(
            (f32::from(meta.size.height) - line_height()).abs() <= 1.,
            "{meta:?}"
        );
        assert!(meta.top() >= cx.debug_bounds("composer-input").unwrap().bottom());
        let mut bounds = Vec::new();
        for &id in ids {
            let b = cx
                .debug_bounds(id)
                .unwrap_or_else(|| panic!("missing {id}"));
            assert!(
                b.left() >= meta.left()
                    && b.right() <= meta.right()
                    && b.top() >= meta.top()
                    && b.bottom() <= meta.bottom(),
                "{id} clipped: {b:?} in {meta:?}"
            );
            assert!(b.size.width >= px(18.), "{id} too narrow: {b:?}");
            assert!(
                (b.center().y - meta.center().y).abs() <= px(1.),
                "{id} not centered"
            );
            assert!(
                bounds.iter().all(|other| !b.intersects(other)),
                "overlap at {id}"
            );
            bounds.push(b);
        }
    }

    fn assert_repository(cx: &mut VisualTestContext, has_git: bool) {
        let repo = cx.debug_bounds("location").unwrap();
        let meta = cx.debug_bounds("chat-metadata").unwrap();
        assert_eq!(repo.left(), meta.left());
        assert!(repo.bottom() <= cx.debug_bounds("attach-photo").unwrap().top());
        assert!(repo.bottom() <= cx.debug_bounds("composer-input").unwrap().top());
        assert!((f32::from(repo.size.height) - git_info::summary_height()).abs() <= 1.);
        let git = cx.debug_bounds("composer-git-status");
        assert_eq!(git.is_some(), has_git);
        if let Some(git) = git {
            assert_eq!(git.top(), repo.top());
            assert_eq!(git.bottom(), repo.bottom());
            assert_eq!(git.right(), meta.right());
            assert!(repo.right() < git.left());
            assert!(repo.size.width >= px(64.) && git.size.width > repo.size.width);
        } else {
            assert_eq!(repo.right(), meta.right());
        }
    }

    const COMPUTER: &[&str] = &["pill-runtime", "pill-machine", "pill-model", "pill-account"];

    #[gpui::test]
    fn new_cloud_chat_only_shows_its_own_selection_or_receipt(cx: &mut TestAppContext) {
        let _settings = crate::system::settings_fixture(1., false, false);
        let (view, cx) = mount(cx);
        view.update(cx, |app, cx| {
            app.session.phase = ConnectionPhase::Connected;
            app.session.session_id = Some("other-vm".into());
            app.session.auth_method = Some("api_key".into());
            app.new_tab(cx);
            app.session.phase = ConnectionPhase::Connecting;
            cx.notify();
        });
        resize(&view, cx, 320.);
        assert_line(cx, &["pill-runtime", "pill-machine", "pill-model"]);
        assert!(cx.debug_bounds("pill-account").is_none());
        assert!(cx.debug_bounds("pill-cost").is_none());
        let sid = "session_exec-method";
        view.update(cx, |app, _| {
            app.session = session_facts::sandbox_session(sid);
            // Neither a retained runtime identity nor a picker entry is a current receipt.
            app.session.auth_method = Some("oauth".into());
            app.session.routes = serde_json::from_value(json!([{
                "model":"gpt-5.1", "provider":"OpenAI", "api_method":"openai-api", "available":true, "detail":""
            }])).unwrap();
        });
        for (selected, served, expected) in [
            (None, None, None),
            (Some("oauth"), None, Some("OAuth")),
            (Some("api_key"), None, Some("API key")),
            (Some("api_key"), Some("oauth"), Some("OAuth")),
            (Some("api_key"), Some("future"), None),
            (None, None, None),
        ] {
            view.update(cx, |app, cx| {
                app.session.apply(ConnectionOutput::ServingRoute {
                    session_id: sid.into(),
                    route: ServingRoute {
                        provider: Some("openai"), model: Some("gpt-5.1".into()),
                        auth_method: served, selected_auth_method: selected, reasoning_effort: None,
                        selected_account_masked_email: None,
                        session_api_cost: Some(SessionApiCost { nanos: 100, partial: false }),
                    },
                });
                assert_eq!(Labels::for_session(&app.session, None).method, expected);
                cx.notify();
            });
            draw(cx);
            assert_line(cx, &["pill-runtime", "pill-machine", "pill-model", "pill-provider"]);
            assert_eq!(cx.debug_bounds("pill-account").is_some(), expected.is_some());
            assert!(cx.debug_bounds("pill-cost").is_none());
        }
        tap(cx, "pill-provider");
        view.read_with(cx, |app, _| assert!(app.model_picker));
    }

    #[gpui::test]
    fn compact_computer_model_detail_only_speaks_reported_methods(cx: &mut TestAppContext) {
        let _settings = crate::system::settings_fixture(3.1, false, false);
        let (view, cx) = mount(cx);
        let mut computer = row();
        computer.context.as_mut().unwrap().execution_environments = Some(vec![jcode_mobile_core::ExecutionEnvironment {
            kind: jcode_mobile_core::EnvironmentKind::Device, name: "desk".into(), state: jcode_mobile_core::EnvironmentState::Idle,
        }]);
        view.update(cx, |app, cx| app.open_local_chat(computer.clone(), None, cx));
        for (method, detail) in [
            (Some("oauth"), "Model: Opus 5.5. Authentication: OAuth"),
            (Some("private"), "Model: Opus 5.5"),
            (None, "Model: Opus 5.5"),
        ] {
            computer.context.as_mut().unwrap().auth_method = method.map(str::to_owned);
            view.update(cx, |app, cx| {
                app.apply_local_poll(app.active_tab, Ok(jcode_mobile_core::mobile_sync::SyncedTranscript {
                    session: computer.clone(), messages: vec![],
                }), None);
                cx.notify();
            });
            resize(&view, cx, 280.);
            assert_line(cx, &["pill-runtime", "chat-environments", "pill-model"]);
            assert!(cx.debug_bounds("pill-account").is_none());
            tap(cx, "pill-model");
            view.read_with(cx, |app, _| assert_eq!(app.test_toast(), Some(detail)));
        }
    }

    #[test]
    fn api_price_distinguishes_unknown_zero_tiny_and_incomplete_costs() {
        for (nanos, text) in [(0, "$0.00"), (1, "<$0.001"), (5_200_000, "~$0.005"),
            (1_254_000_000, "~$1.25"), (u64::MAX, "~$18.4B")] {
            let label = CostLabel::new(SessionApiCost { nanos, partial:false }, 10.5, 296.);
            assert_eq!(label.text, text);
        }
        let label = CostLabel::new(SessionApiCost { nanos:12_340_000, partial:true }, 10.5, 296.);
        assert_eq!(label.text, "~$0.012+");
        assert_eq!(label.detail, "Estimated API cost this session: $0.01234 (partial, priced calls only)");
        for method in [None, Some("paid"), Some("subscription"), Some("credits")] {
            assert_eq!(method_label(method), None);
        }
        for provider in ["serverless", "openai:private", "a@example.com", "sk-private"] {
            assert_eq!(provider_label(Some(provider)), "");
        }
    }

    #[gpui::test]
    fn live_api_cost_stays_inside_one_row_and_follows_only_this_route(cx: &mut TestAppContext) {
        let (view, cx) = mount(cx);
        let update = |id: &str, method, nanos: Option<u64>| ConnectionOutput::ServingRoute {
            session_id: id.into(),
            route: ServingRoute {
                provider: Some("anthropic"), model: Some("claude-opus-5-5".into()), auth_method: method,
                selected_auth_method: None,
                selected_account_masked_email: None,
                reasoning_effort: Some("medium".into()),
                session_api_cost: nanos.map(|nanos| SessionApiCost { nanos, partial: false }),
            },
        };
        let sid = "session_exec-cost";
        view.update(cx, |app, cx| {
            app.session = session_facts::sandbox_session(sid);
            app.session.model_name = Some("old".into());
            app.session.provider_name = Some("serverless".into());
            app.session.auth_method = Some("oauth".into());
            app.session.apply(update(sid, Some("api_key"), Some(172_000_000)));
            app.session.apply(update("other", Some("oauth"), None));
            let labels = Labels::for_session(&app.session, None);
            assert_eq!((labels.provider.as_str(), labels.model.as_str(), labels.method), ("Anthropic", "Opus 5.5", Some("API key")));
            cx.notify();
        });
        for scale in [1., 1.6, 2., 3.1] {
            let _settings = crate::system::settings_fixture(scale, false, false);
            for width in [280., 320., 390., 430., 700.] {
                resize(&view, cx, width);
                assert_line(cx, &["pill-runtime", "pill-machine", "pill-model", "pill-account", "pill-cost"]);
                if scale == 1. { assert_line(cx, &["pill-provider", "pill-account", "pill-cost"]); }
                let amount = cx.debug_bounds("pill-cost").unwrap();
                assert_eq!(amount.right(), cx.debug_bounds("chat-metadata").unwrap().right());
            }
        }
        let _settings = crate::system::settings_fixture(1., false, false);
        resize(&view, cx, 320.);
        tap(cx, "pill-cost");
        view.read_with(cx, |app, _| {
            assert_eq!(app.test_toast(), Some("Estimated API cost this session: $0.172"));
            assert!(!app.model_picker);
        });
        view.update(cx, |app, cx| {
            app.session.apply(update(sid, Some("api_key"), Some(1_543_000_000)));
            app.session.execution_environments = Some(vec![jcode_mobile_core::ExecutionEnvironment {
                kind:jcode_mobile_core::EnvironmentKind::Device, name:"workstation".into(), state:jcode_mobile_core::EnvironmentState::Busy,
            }]);
            app.composer.update(cx, |input, cx| input.set_text("draft", cx));
            cx.notify();
        });
        tap(cx, "composer-input");
        draw(cx);
        assert_line(cx, &["pill-runtime", "pill-cost", "chat-environments"]);
        tap(cx, "pill-cost");
        view.read_with(cx, |app, cx| {
            assert_eq!(app.test_toast(), Some("Estimated API cost this session: $1.543"));
            assert!(app.keyboard_up && !app.model_picker);
            assert_eq!(app.composer.read(cx).text(), "draft");
        });
        for (auth, cost) in [(Some("oauth"),Some(300)), (None,Some(80)), (Some("api_key"),None)] {
            view.update(cx, |app, cx| { app.session.apply(update(sid,auth,cost)); cx.notify(); });
            draw(cx);
            assert!(cx.debug_bounds("pill-cost").is_none());
        }
    }

    #[gpui::test]
    fn sandbox_changes_only_the_machine_mark_and_tap_description(cx: &mut TestAppContext) {
        let _settings = crate::system::settings_fixture(1., true, false);
        let (view, cx) = mount(cx);
        resize(&view, cx, 320.);
        let target = cx.debug_bounds("pill-machine").unwrap();
        for active in [false, true, false] {
            if active {
                view.update(cx, |app, cx| {
                    app.session = session_facts::sandbox_session("session_exec-chat");
                    cx.notify();
                });
            }
            draw(cx);
            assert_line(cx, &["pill-runtime", "pill-machine", "pill-model"]);
            assert!(cx.debug_bounds("pill-account").is_none());
            assert_eq!(cx.debug_bounds("pill-machine").unwrap().size, target.size);
            tap(cx, "pill-machine");
            view.read_with(cx, |app, _| {
                let facts = Labels::for_session(&app.session, None);
                let line = Line::fit(&facts, false, true, facts.method, None, 100);
                assert_eq!(line.runtime, Some(RuntimeMark::Cloud));
                assert_eq!(line.machine, "");
                assert_eq!(facts.machine.icon(), Icon::Kernel { active });
                let detail = if active { "Execution machine: Sandbox" } else { "No active execution environment" };
                assert_eq!(app.test_toast(), Some(detail));
                assert!(!app.dir_picker && !app.model_picker);
            });
            if active {
                view.update(cx, |app, cx| {
                    app.session.apply(ConnectionOutput::Phase(ConnectionPhase::Disconnected));
                    cx.notify();
                });
            }
        }
    }

    #[gpui::test]
    fn standalone_repo_stays_above_editor_and_footer_stays_compact(cx: &mut TestAppContext) {
        let _settings = crate::system::settings_fixture(1., false, false);
        let (view, cx) = mount(cx);
        for typing in [false, true] {
            if typing {
                tap(cx, "composer-input");
            }
            for width in [320., 390., 430.] {
                resize(&view, cx, width);
                let footer = cx.debug_bounds("chat-composer").unwrap();
                let meta = cx.debug_bounds("chat-metadata").unwrap();
                let send = cx.debug_bounds("send").unwrap();
                let editor_bottom = send.bottom();
                assert_eq!(send.size.height, px(44.));
                assert_eq!(meta.top() - editor_bottom, footer.bottom() - meta.bottom());
                assert!(footer.bottom() - editor_bottom <= px(26.));
                assert!(meta.size.height >= px(22.));

                assert_repository(cx, false);
                let machine = cx.debug_bounds("pill-machine").unwrap();
                let runtime = cx.debug_bounds("pill-runtime").unwrap();
                assert_eq!(runtime.left(), meta.left());
                assert_eq!(runtime.size.width, px(20.));
                assert_eq!(machine.left() - runtime.right(), px(6.));
                assert!(cx.debug_bounds("pill-account").is_none());
                if !typing {
                    let model = cx.debug_bounds("pill-model").unwrap();
                    assert!(model.left() > machine.right());
                    assert_eq!(model.right(), meta.right());
                }
            }
        }
    }

    #[gpui::test]
    fn cloud_line_keeps_git_and_picker_controls_distinct_at_large_text(cx: &mut TestAppContext) {
        let (view, cx) = mount(cx);
        view.update(cx, |app, cx| {
            app.session.phase = ConnectionPhase::Connected;
            app.session.session_id = Some("vm".into());
            app.session.auth_method = Some("oauth".into());
            app.session.model_name = Some("custom-model".repeat(10));
            app.session.reasoning_effort = Some("medium".into());
            app.session.account_masked_email = Some("w***k@example.com".into());
            app.session.working_dir = Some("/projects/日本語-long-repository".repeat(8));
            app.seed_git_demo("git");
            app.git_info.open = false;
            cx.notify();
        });
        for scale in [1., 1.6, 2., 3.1] {
            let _settings = crate::system::settings_fixture(scale, false, false);
            for width in [320., 390., 700.] {
                resize(&view, cx, width);
                assert_line(
                    cx,
                    &[
                        "pill-runtime",
                        "pill-machine",
                        "pill-account",
                        "pill-model",
                        "pill-effort",
                    ],
                );
                assert_repository(cx, true);
            }
        }
        let _settings = crate::system::settings_fixture(1.6, false, false);
        resize(&view, cx, 320.);
        tap(cx, "location");
        view.read_with(cx, |app, _| {
            assert!(app.dir_picker && !app.git_info.open && !app.model_picker)
        });
        tap(cx, "dir-dismiss");
        tap(cx, "composer-input");
        cx.simulate_resize(gpui::size(px(320.), px(568.)));
        view.update(cx, |app, cx| {
            app.seed_git_demo("git-clean");
            app.git_info.open = false;
            app.device = Some((320., 568.));
            app.inset_anim = None;
            cx.notify();
        });
        draw(cx);
        assert_repository(cx, true);
        let keyboard = cx.debug_bounds("sim-keyboard").unwrap();
        assert!(cx.debug_bounds("chat-metadata").unwrap().bottom() <= keyboard.top());
        tap(cx, "composer-git-status");
        view.read_with(cx, |app, _| {
            assert!(app.git_info.open && !app.dir_picker && !app.model_picker)
        });
    }

    #[gpui::test]
    fn sends_to_cloud_is_inline_only_when_ready_and_survives_typing(cx: &mut TestAppContext) {
        let _settings = crate::system::settings_fixture(1.6, false, false);
        let (view, cx) = mount(cx);
        view.update(cx, |app, cx| {
            let mut archive = row();
            archive.live = false;
            app.open_local_chat(archive, None, cx);
            app.session.phase = ConnectionPhase::Disconnected;
            assert!(!app.local_chat_cloud_failover(&app.session));
            cx.notify();
        });
        resize(&view, cx, 320.);
        assert!(cx.debug_bounds("composer-sends-to-cloud").is_none());
        view.update(cx, |app, cx| {
            app.session.phase = ConnectionPhase::Connected;
            cx.notify();
        });
        {
            let _large = crate::system::settings_fixture(3.1, false, false);
            resize(&view, cx, 320.);
            assert_line(cx, &["pill-runtime"]);
            assert!(cx.debug_bounds("composer-sends-to-cloud").is_some());
            assert!(cx.debug_bounds("pill-machine").is_none());
            assert_repository(cx, false);
        }
        resize(&view, cx, 320.);
        assert_line(cx, &["pill-runtime", "pill-machine"]);
        assert_repository(cx, false);
        assert!(cx.debug_bounds("pill-account").is_none());
        assert!(cx.debug_bounds("pill-model").is_none());
        let warning = cx.debug_bounds("composer-sends-to-cloud").unwrap();
        assert_eq!(
            warning.size.width,
            cx.debug_bounds("pill-runtime").unwrap().size.width
        );
        tap(cx, "pill-runtime");
        view.read_with(cx, |app, _| assert!(!app.dir_picker && !app.model_picker));
        tap(cx, "composer-input");
        draw(cx);
        assert_line(cx, &["pill-runtime", "pill-machine"]);
        assert_repository(cx, false);
        assert_eq!(
            warning.size,
            cx.debug_bounds("composer-sends-to-cloud").unwrap().size
        );
        assert!(cx.debug_bounds("pill-account").is_none());
        assert!(cx.debug_bounds("pill-model").is_none());

        cx.update(|window, cx| window.blur(cx));
        view.update(cx, |app, cx| {
            app.focus_tab(0, cx);
            assert!(app.swipe.feed(-105., 0., std::time::Instant::now()));
            cx.notify();
        });
        draw(cx);
        assert!(cx.debug_bounds("composer-sends-to-cloud").is_none());
        assert!(cx.debug_bounds("preview-composer-sends-to-cloud").is_some());
    }

    #[gpui::test]
    fn computer_line_preserves_distinct_controls_and_preview_ownership(cx: &mut TestAppContext) {
        let (view, cx) = mount(cx);
        view.update(cx, |app, cx| {
            let mut computer = row();
            let context = computer.context.as_mut().unwrap();
            context.execution_machine = Some("workstation".repeat(12));
            context.model = Some("custom-model".repeat(14));
            context.repo = Some("wide-project".repeat(12));
            app.open_local_chat(computer, None, cx);
            cx.notify();
        });
        for scale in [1., 1.6, 2.] {
            let _settings = crate::system::settings_fixture(scale, false, false);
            for width in [280., 320., 390., 430., 1024.] {
                resize(&view, cx, width);
                assert_line(cx, COMPUTER);
                assert_repository(cx, false);
            }
        }
        resize(&view, cx, 320.);
        for id in COMPUTER.iter().copied().chain(["location"]) {
            tap(cx, id);
            view.read_with(cx, |app, _| {
                assert!(!app.dir_picker && !app.model_picker && !app.git_info.open)
            });
        }
        view.update(cx, |app, cx| {
            app.focus_tab(0, cx);
            assert!(app.swipe.feed(-105., 0., std::time::Instant::now()));
            cx.notify();
        });
        draw(cx);
        for id in [
            "preview-pill-runtime",
            "preview-pill-machine",
            "preview-location",
            "preview-pill-model",
            "preview-pill-account",
        ] {
            assert!(cx.debug_bounds(id).is_some(), "missing {id}");
        }
        let repo = cx.debug_bounds("preview-location").unwrap();
        assert!(repo.bottom() <= cx.debug_bounds("preview-composer-input").unwrap().top());
        assert_eq!(
            repo.size.width,
            cx.debug_bounds("preview-chat-metadata").unwrap().size.width
        );
        view.read_with(cx, |app, _| {
            assert_eq!(
                Labels::for_session(&app.session, app.computer_session(app.active_tab)).repo,
                "/repo"
            );
            let p = &app.parked[0];
            assert_eq!(
                Labels::for_session(&p.session, app.computer_session(p.id)).method,
                Some("OAuth")
            );
        });
    }
}
