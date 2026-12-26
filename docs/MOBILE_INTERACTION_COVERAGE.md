# Mobile interaction coverage inventory

## What this records

Private Firefox has offline Settings and Markdown hit tests. These cover the
recording guard, preserved draft, narrow layout and in-app-only review link.
No GPUI fixture can enroll a phone or access a browser. Pairing, system
biometrics, a real pinned network connection, camera cleanup and protected
foreground transitions need separate physical-device acceptance with synthetic
data. See [Private Firefox](PRIVATE_FIREFOX.md).

Native Mermaid diagrams have GPUI checks for streaming, literal fallback,
shared layout, independent selection, path and label taps, clipboard contents,
focused zoom, pinch, pan and fit. Raw synced-chat contacts exercise scroll and
tab isolation. Check native text selection, screen-reader traversal and gesture
arbitration on phones separately.

The single status line under the composer has GPUI checks for paging, keyboard
focus, fixed editor position and chat ownership. Synthetic snapshots cover
active, idle, disconnected, empty and stale reports. Verify VoiceOver focus
and announcements with the native keyboard on an iPhone separately.

Photo attachments have rendered regressions for opening the source menu,
canceling an import, removing a draft photo, and sending a photo-only prompt. Synthetic callback
tests cover late picker results remaining with their original tab and ignored
results after sign-out. Auto-send reserves the photos attached at the start of a
voice gesture and keeps later edits separate. The ledger explicitly leaves native camera permission,
capture, library selection, swipe dismissal and real model delivery as device
acceptance gaps. Assistant-image coverage additionally supplies a real encoded
PNG in a synced snapshot and verifies a visible preview plus successful GPUI
image decoding. The tests check the larger bitmap at first fit and after zoom,
small map thumbnails, and a single number to the left of the active workspace’s
tabs in chat and on the map. Live and restored SDK image-anchor reducer tests are separate
from that UI regression. Computer-synced photo submission also has HTTP contract and
synthetic draft-ownership tests, which do not replace that device acceptance.

Video regressions tap a draft, a sent prompt and a tool attachment in a synced
reply. They exercise the desktop fallback and microphone guard, not the native
decoders. On both phones verify play, pause, seeking, replay, unsupported codecs,
closing during load and backgrounding. Check audio again after voice capture.

Rightward pulls on fitted prompt and assistant photos check the exact
image, replacement, reversal, cancellation and per-tab draft ownership. The SDK
loopback checks image bytes and queue recall. A separate HTTP test verifies
computer delivery without a reply-specific wire field. Check the keyboard and
selection haptic on device.

A draft tap opens the selected photo at screen fit outside the chat gesture tree.
GPUI checks detail resolution, pan, pinch, dismissal, tab changes and an unchanged
caption. A loopback history test replaces a stale pin and jumps through two pages
to the original captioned photo without including its bytes in the hint.

`MOBILE_INTERACTION_COVERAGE.json` is the reviewed, machine-readable ledger.
`src/app/coverage_inventory.rs` uses `syn` to follow the Rust module graph from
`src/main.rs` and `src/lib.rs` when present. It inventories production functions
that render UI, own `on_*` / `capture_*` call sites, declare handlers with those
prefixes, or construct identifiable control families. Test-only modules,
functions, and their external files are excluded from production counts.
Regression references must name a reachable function with `#[test]` or
`#[gpui::test]`, as discovered from the parsed source rather than text matching.

The reviewed snapshot records **234 owners, 232 static event-call sites, and
440 control/helper-family sites**. Of those owners, 218 have named regression
evidence and 16 have only explicit gap or platform/device requirements. These
are inventory counts, not a behavioral coverage percentage. Coverage remains
partial even where a row names a passing test.

This is a change detector and coverage checklist, not a proof of interaction
correctness. A row with named tests does not mean every callback in that
function is exercised. Evidence notes describe tested subsets, with remaining
gaps or device requirements recorded explicitly. No claim is made that every
interleaving, viewport, accessibility action, platform callback, or live service
response has been covered.

### Evidence categories

- **`hit_tested`**: an existing test injects input into rendered GPUI controls.
  Read the note for the actual route exercised. Bounds-only rendering assertions
  are not labeled hit-tested merely because the control has a debug selector.
- **`state_model_mocked`**: a test directly invokes a model/action/completion
  seam, injects fake service state/results, or asserts rendered layout without
  driving that callback through its hit target. This is not native OS or live
  network coverage.
- **`platform_device_required`**: the remaining behavior needs an iPhone,
  simulator with the native bridge, OS permission/UI, credentials, or an
  explicitly authorized service session. No automated pass is implied.
- **`gap`**: an interaction or visual branch has no focused regression evidence
  recorded here. A broad fuzz test or another test in the same file is not
  silently promoted to full coverage.

## Human checklist

The names below are entry points into the existing regression suite. The JSON
uses unambiguous file/module-qualified names and validates that they still
exist. These sections cover the three application screens plus overlays and
external entry points.

| Surface / action family | Existing evidence | Remaining boundary |
| --- | --- | --- |
| GitHub in Settings | GPUI tests open the links, reject unrelated clipboard text and check account changes and narrow layouts. Runtime tests separately push and fetch against an isolated Git server. | Verify the paste prompt, secure storage across restarts and a scoped push from a signed phone. See [GitHub sandbox access](CLOUD_RUNTIME.md#github-in-a-mobile-sandbox). |
| Sign-in screen, provider layout | `phone_sign_in_offers_apple_and_google_before_email_code` checks rendered provider/form layout | Actual Apple and Google buttons launch native/browser flows. Provider success, permission denial, and callback delivery still need platform/service checks. |
| Email code form and use-other-email | `email_auth_outcomes_retry_cancel_and_stale_success_are_isolated` injects auth completions and hit-tests the local cancellation control | Delivery of an email, account persistence, real verification, and provider failures are not exercised. |
| Browser login cancellation | `browser_cancel_old_failure_and_old_success_cannot_replace_new_login` injects old/current completion identities | Native browser launch, OAuth return URLs, and real cancellation timing need a platform run. |
| Interactive sign-in illustration | `raw_touch_rotates_the_rendered_donut` drives touch through the rendered illustration | Cross-platform mouse capture, multi-pointer conflicts, and animation smoothness need manual checks. |
| Slow or disconnected chats | GPUI advances a single open past five seconds, replaces a stale pump, taps a read-only computer retry, and checks reader position, pending voice, media and draft recovery. Gated sockets distinguish delayed history from a failed turn. Cloud tests require a single POST across a dropped stream and result lookup. | On iOS and Android check cold offline launch, Wi-Fi to cellular handoff, backgrounding and recovery. Verify VoiceOver or TalkBack announcements. A route returning is not proof the server is reachable. |
| Cached chat connection advice | Tap the timed pill without reconnecting or sending. Check expiry, dismissal, tab and cause changes, pending receipts, poll ownership and scrolling through the tip. At 320pt and 1.6× text, type with a photo and both the Cloud destination and help visible. A brief phone outage before submission keeps voice, copy and external prompts for review. | Injected paths, GPUI touch, a simulated keyboard and a local transfer fixture. Verify guidance with native keyboards and screen readers on both platforms. |
| Chat transcript and follow state | `live_tools_release_follow_on_small_upward_scroll`, `attached_cloud_history_and_footer_stay_inside_phone` check scroll/follow and narrow layouts | Live socket streaming and every tool/markdown branch are not implied by fixture rendering. |
| Inline HTML | `mounts_without_opening_and_only_the_title_can_expand` checks a connected first mount and matching reader. `full_width_header_opens_the_reader_at_large_type` checks a narrow screen. `preview_prompt_is_a_bounded_unsent_draft_not_a_url` checks handoff to a separate draft. | GPUI uses a recording host. Check browser return, pickers and screen-reader activation on each platform. See [connected previews](INLINE_HTML.md) for WebKit and Android fixtures. |
| Prompt handoff | `pinned_prompt_unfolds_to_the_inline_bubble_in_both_directions` checks each side of contact and the compact height. `pinned_prompt_hands_off_without_covering_the_incoming_turn` checks the outgoing clip. `pinned_prompt_large_type_keeps_the_width_of_a_late_paste_line` checks a 320-point screen at 1.6× text. | Uses native layout bounds and simulated scrolling, not physical touch momentum. |
| Swipe to take back | Raw contacts withdraw one queued row by ID, not caption. The SDK loopback waits for an exact receipt across refresh and parking. Tests cover a held Stop turning into Send, active drafts, duplicate captions, media, voice reservations and cancellation. The computer fixture promotes a row before lift. | Only unsent Direct worker requests can be claimed locally. Verify physical gestures, haptics and live timing on device. |
| Prompt media and queue | `pinned_prompt_docks_after_live_photo_rows` zooms the final thumbnail in place, docks the caption, then jumps back. `gutter_numbers_preserve_full_prompt_width_and_queue_positions` checks a separate rounded badge beside the shaped card. Queued prompts use colored text without an extra status line. | Fixture photos, not native capture. Queue positions do not predict eventual turn numbers. |
| Prompt numbers and previews | `cloud_history_offset_numbers_active_and_parked_pins` and `synced_prompt_count_correction_withdrawal_and_parked_parity` check #100 on screen and during a swipe. `peek_and_photo_only_prompts_remain_tappable_without_an_ordinal` and `verified_prior_prompt_keeps_100_across_a_split_page_jump` exercise both jump paths. | Cloud events are injected. Computer counts come from fixtures, not a deployed backend. Verify VoiceOver and physical scrolling on device. |
| Earlier messages | `earlier_history_starts_before_the_edge_and_keeps_the_visible_row` checks the scroll anchor during prefetch. `earlier_history_prefetch_retries_preserves_position_and_jumps_to_new_tail` taps retry after a failed read and jumps to the latest window. `short_history_fills_automatically_without_releasing_follow` checks automatic fill. | Loopback pages and modeled offsets, not device momentum or live service latency. |
| Turn activity | `narrow_synced_row_keeps_time_and_one_line_across_phase_changes` checks elapsed time at narrow widths. `provider_phases_and_usage_are_scoped_to_this_turn` and `synced_tools_and_progress_never_borrow_cloud_metrics` distinguish reported Cloud usage from computer progress. | Synthetic status events, not live provider reporting or device timer accuracy. |
| Latest pill | `latest_age_refreshes_only_at_label_changes_and_never_replaces_activity` checks the idle age and live label. `visible_latest_age_wakes_once_and_jump_cancels_the_next_wakeup` checks the timer and jump. | A simulated clock and GPUI taps do not verify native screen-reader announcements. |
| Transcript glass | `board_underpaint_keeps_native_scroll_and_preview_geometry` checks that the native prompt scrolls behind the board without showing a second copy of pinned text. `unpinned_transcript_fades_only_at_scrolled_edges` and `edge_fades_track_scroll_even_without_pins_and_yield_to_incoming_prompts` check both edges. | Measured paper edges, GPUI quads and synthetic glyphs, not iOS compositing or device GPU performance. |
| Pinned todo swipes | `sideways_drag_over_tall_board_moves_only_the_panel` checks reversal, cancellation, vertical scrolling and scroll position on return. `expanded_board_and_compact_neighbor_keep_their_own_height` checks both directions. | GPUI checks bounds and gesture routing. Verify wrapping and ellipses with large text on a phone. |
| Doom Scroll Mode | Double-tap or hold a message to toggle. Swipe up for the next ready chat, down to retrace, left to defer in Inbox and right to restore in Backlog. The review tests exercise live completion, running-only lists, preserved drafts and sends. The computer layout tests check busy changes during a held swipe and newly completed plans across workspaces. | Offline GPUI and synthetic conversations. Check one-handed timing, haptics and VoiceOver on device. |
| Session swipe previews | `swipe_shows_real_local_rows_before_lift_both_ways` reveals each neighbor on a small drag. `swipe_cloud_reply_paints_only_the_exposed_window_before_lift` rejects stale or hidden replies. | Computer reads use loopback and Cloud replies are injected. Native gesture timing still needs a device. |
| Empty composer voice hint | `voice_pull_hint_tap_focuses_the_editor_without_recording` types through the hint. `voice_pull_hint_yields_to_blockers_and_a_shallow_pull` checks the handoff to the mic and back. | Check screen-reader announcements and microphone permission timing on device. |
| Composer, typed draft, send/stop | `composer_send_disabled_for_disconnected_missing_session_and_blank_input`, `composer_send_records_local_message_then_queues_processing_followup`, `composer_stop_requires_ready_session_and_does_not_fake_cancel_ack` hit-test readiness, local send/queue and stop-request behavior | No socket exists. Local optimistic intent is not server receipt, interruption, cancellation acknowledgment, or native audio capture. |
| Transcript tool rows and jump/error controls | `transcript_tool_badge_is_right_aligned_and_taps_do_not_expand`, `working_pill_has_a_compact_face_and_full_tap_area`, `transcript_jump_control_restores_follow_without_discarding_draft`, `transcript_and_empty_error_banners_dismiss_safely_offline` | Estimates depend on the text supplied by the session. Physical device behavior still needs checking. |
| Session overview | Hold a tab or chat message and choose **Show map**, or pinch with two fingers. Pointer, pan and pinch move a blue ring. A full spread opens that card only on release. Raw pinch and spread, retained intermediate sizes, cancellation, navigation at partial zoom and full Fit, live transcript changes, stacked windows and draft ownership are tested. | Verify physical two-finger recognition and reduced motion on device. |
| Notification Center and activities | `notification_banners_limit_actions_and_model_suppression`, `live_workspace_uses_placement_not_urgency_and_still_opens_by_id` and `large_type_reduces_rows_instead_of_clipping_a_link` exercise action limits, mapped taps, overflow and narrow displays. | Synthetic offline GPUI, not APNs delivery, VoiceOver or real WidgetKit geometry. |
| Inline photos | Synthetic pinch, drag and tap-to-zoom on sent, generated and draft photos. Tapping again fits the image without leaving chat or changing the draft. | Large-photo memory pressure and platform touch precision still need device checks. |
| Computer and Cloud quotas | Real renderer with synthetic attached, duplicate and expired account reports. The full inventory can be opened on a narrow screen. | These tests never request provider quota or sign in. |
| Workspace tabs | `crowded_header_fits_and_switches_all_tabs` checks the single fitted row. `paging_stops_at_workspace_edges_and_skips_interleaved_cloud_tabs` and `holding_another_workspace_for_options_does_not_focus_it` exercise row boundaries, previews, map switching and touch jitter. | Narrow marks keep full-height targets. Physical touch precision, frame pacing and VoiceOver still need a device. |
| Composer routing | `metadata_picker_actions_preserve_each_tabs_unsent_draft` hit-tests model, sign-in method and location paths. Runtime and executor align left. Model and method align right without email. `sends_to_cloud_is_inline_only_when_ready_and_survives_typing` checks the destination with and without the keyboard. `synced_history_is_not_a_disconnect_and_only_live_sessions_accept_commands` exercises saved history, a failed read and live recovery. | Computer details reveal the full label rather than opening Cloud controls. Loopback reads do not exercise physical devices or a live transfer. |
| Composer context and limits | `usage_fits_beside_the_route_without_moving_the_editor` and `activity_usage_and_cost_share_the_route_even_at_maximum_text` check the shared line at narrow widths and large type. `usage_yields_to_the_keyboard_and_keeps_the_long_draft` checks editing. `live_limits_use_the_same_host_and_never_borrow_cloud_context_in_a_swipe` checks source ownership. | Simulated keyboard and injected reports only. A computer heartbeat reports limits, not context tokens. Native VoiceOver and live provider reporting need device checks. |
| Header, session tabs, drawer entry | The top-right plus creates a tab without losing the previous draft. Raw tests exercise the leftmost 10% boundary, full close across the scrim, and swiping beyond the last tab with and without an account. | Physical momentum and VoiceOver require device checks. |
| Map insertion and movement | Move both fingers during the first pinch, lift either and keep dragging. Tap a gap in a phone strip, desktop stack or between columns. A drag over a gap never inserts. The laptop draft opens on tap and retains typing and photos until confirmation. | Loopback laptop only. No fabricated window or automatic Cloud fallback. |
| Laptop creation | Hold a message on a busy laptop and open a new session there. Verify separate drafts and rejection of stale destinations. | Fixture HTTP receipts, not live inference. |
| Transcript detail | Verify compact swarm notices, diff counts before tokens, web intent or query and cleaned citations on screen and clipboard. | Synthetic histories and streams, no live provider. |
| Flat session drawer and search | `drawer_live_first_and_search_hit_test` checks live-first ordering across computer and cloud sessions, types a title query and opens the matching row. `drawer_search_pointer_focus_routes_typed_filter_and_result` also checks focus and Home/Delete routing | Native IME and concurrent live inventory updates need separate checks. |
| Drawer tab and session rows | `drawer_merged_tab_close_hit_test` swipes a tab closed without deleting history. Branch search, the second metadata line, drag reversal and the last-tab guard have separate regressions. `live_drawer_row_opens_chat_instead_of_cloud_transfer` opens the computer chat | Screen-reader activation and live remote resume are not exercised. |
| Older sessions and pagination | `local_sidebar_discloses_more_and_searches_hidden_sessions` scrolls to and taps Show older sessions, sets a query directly and opens a result beyond the expanded page | This checks fixture pagination, not remote history retrieval. |
| Drawer modal scroll containment | `drawer_scroll_does_not_move_transcript_or_release_follow` injects wheel input across list/pinned/scrim areas | Native momentum and multi-touch transitions still require device checks. |
| Directory sheet and direct edge new session | `directory_sheet_hit_test_invalid_same_valid_and_dismiss`, `directory_recent_row_and_start_suggestions_hit_test`, `right_edge_new_session_has_no_directory_sheet_and_preserves_draft` | Actual remote path validation and directory listing use services. Fixtures do not prove the remote directory exists. |
| Model picker and route variants | `model_picker_bare_selection_same_selection_and_dismiss_hit_test`, `model_picker_unavailable_route_is_inert_and_available_route_selects` | Provider provisioning and actual model changes across a live connection are not exercised. |
| Tab action menu | `tab_shortcuts_use_the_held_workspace_not_the_active_tab` checks both new-session destinations and preserved drafts at 320 points. `tab_menu_switch_close_others_and_disabled_fork_hit_test` and `tab_menu_owns_overlaps_and_local_actions` cover switch/close-others/disabled-fork, direct dismiss, synthetic clipboard copy, last/current close variants and overlapping underlying controls | Enabled remote fork, native clipboard ownership, native hold recognition, and every destructive-close interleaving are separate checks. |
| Message hold menu: selection, fork and fresh sessions | `transcript_menu_has_selection_fork_and_fresh_session_actions`, `message_shortcuts_start_fresh_and_preserve_the_source`, `shortcuts_never_substitute_a_different_machine_or_missing_directory`, `raw_message_hold_copy_and_cancel_preserve_transcript_and_draft`, `unavailable_fork_is_inert_and_eligibility_requires_cloud_session`, `stale_enabled_fork_handler_rechecks_eligibility_before_forking` | Fixtures check signed-out, missing-directory and synced-computer guards. Repo uses the verified Git root or the tab’s working directory. Home skips the saved directory and recent-session restore. Native passage selection/clipboard behavior and authenticated remote fork creation require platform/service checks. |
| Read-only text selection | `selection_is_read_only_copyable_and_done_releases_focus`, `read_only_transcript_can_select_and_copy_but_not_edit` | Native selection handles, iOS copy menu, VoiceOver, and keyboard hardware combinations need device checks. |
| Rename sheet | `rename_save_cancel_empty_unicode_and_settled_keyboard_viewports`, `rename_submit_commits_once_and_releases_editor_focus`, `rename_transition_discards_selection_menu_and_pending_gesture` | Real keyboard show/hide timing, predictive input and server rename acknowledgment are not exercised. |
| Git above the editor | `composer_git_row_above_editor_opens_only_git`, `computer_git_tracks_live_session_and_never_inspects_cloud` and `composer_git_summary_discards_previous_directory` cover taps, computer presence and directory changes | Actual SSH/cloud Git inspection is intentionally absent. No fetch, pull command, mutation, or remote service is authorized by these tests. |
| Commit provenance and changes | `git_session_dots_follow_creation_receipts_not_log_output_or_push_state` checks receipt-only dots and independent session and unpushed counts. `git_cards_fit_phone_widths_and_expand_without_touching_the_composer` scrolls and opens both disclosures. | Seeded snapshots, not live SSH. |
| Queued prompts | `queued_phone_cards_distinguish_sends_before_first_history`, `queued_phone_cards_match_wrapped_echo_once_and_restore_failure` and `queued_phone_cards_move_from_speech_to_cloud_without_duplicates` check ordered pending cards, echo ownership and review. | Synthetic speech, no microphone. |
| Paged pins and projected plans | `pinned_prompt_outside_the_window_loads_the_real_user_row` loads two loopback pages on tap. `projected_leftmost_plan_stays_with_its_tab_and_completes` checks the active window, parked state and completion count. | Synthetic 5,027-task plan. Native screen readers and touch timing remain device checks. |
| Git refresh and stale results | `mocked_git_results_reject_stale_refresh_account_tab_session_and_directory` uses the real completion seam with fake snapshots/results | Process/network timeout, host authentication, and real repository output are outside these tests. |
| Git overlay scroll containment | `git_overlay_wheel_at_boundaries_never_scrolls_or_releases_transcript` dispatches wheel phases to panel/header | Device momentum, large remote snapshots, and pointer interaction combinations are not exhaustive. |
| Composer voice and waveform | Pull up from the input while scrolled back. Check that the draft and reading position survive and the taller peaks stay inside the reveal. | Simulated audio and gestures only. |
| Quick swipe undo | `voice_native_quick_return_dismisses_before_lift_and_next_pan_can_record` exercises downward movement before and at lift, a fresh pull, and a quick lift to send. Mocked recordings verify that an earlier send and draft edits survive. | Check physical touch, first syllables and the immediate retry on an iPhone. [Measure retained input separately from recognition](LIVE_VOICE.md#checking-latency). |
| Voice scene eligibility and navigation | `scene_voice_eligibility_excludes_every_modal_and_transient_state`, `tab_switch_and_signout_cancel_mocked_pending_voice` directly inspect safe state transitions | Eligibility is tested without actually starting a microphone. Recording ownership still needs native capture tests. |
| Voice startup/hold/release/cancel | `mocked_startup_failure_release_and_retry_states` and existing voice-control tests seed pending capture state and inject failure/release actions | Real permission startup, successful `Recording` acquisition, audio interruption/background callbacks, WAV stop, and the five-minute recording timer require device tests. |
| Voice result/send/draft isolation | `voice_results_preserve_typing_and_never_send`, `quick_voice_send_preserves_unrelated_draft_and_queues_while_processing`, `mocked_callbacks_after_tab_roundtrip_and_signout_are_stale` inject transcript results | Real transcription/upload, microphone audio quality, and server receipt are not covered. |
| Settings navigation and account controls | `settings_disclosures_guard_account_actions_and_keep_defaults` opens one section at a time and checks sign-out, disarming account deletion and unchanged defaults. `simulator_keyboard_settings_narrow_reset_preserves_draft` resets only old launch preferences. | Account deletion and persisted credentials need an explicitly authorized integration run. |
| Clear conversation | `clear_requires_a_second_tap_on_the_same_idle_cloud_tab` exercises cancellation, tab identity, eligibility and confirmation. `local_settings_clear_cannot_erase_a_computer_transcript` excludes computer chats. | No remote data is cleared in this offline fixture. |
| Apple existing-account link panel | `rendered_link_flow_error_retry_busy_code_done`, `rendered_cancel_reopen_rejects_stale_send_and_verify` hit-test the local panel with fake completions; `offline_link_events_cannot_update_a_different_account` checks parent account identity | Actual email/link verification, native Apple authorization and subscription merge/persistence require service/device checks. |
| Drawer sync status | `refresh_and_error_leave_synced_row_bounds_unchanged` checks row placement. `drawer_retry_is_inert_during_lookup_and_phone_loss_then_opens_only_a_draft` taps the status at large text. Catalog and receipt timers have separate account-isolation tests. | The lookup and phone path are simulated. Check real notification delivery and screen-reader activation on device. |
| Inline cloud continuation in the drawer | `continuation_controls_hit_test_offline_busy_uncertain_and_completed` taps the continuation controls offline and opens a completed fixture without removing the original | Remote transfer and real continuation acknowledgment are not performed. |
| Settings cloud inventory and GitHub setup draft | `cloud_settings_render_offline_and_clear_inventory_on_logout`, `setup_preserves_existing_composer_draft`, `setup_requires_approval_and_forbids_secret_disclosure` | Real cloud inventory/SSH and credential/browser authorization are deliberately excluded. Tests do not verify actual GitHub authentication. |
| Sign-out lifecycle cleanup | `logout_clears_transient_ui_focus_and_cross_account_pending_actions` and voice/navigation tests assert transient cleanup | OS push token deregistration, account-file deletion, active sockets, and real concurrent auth callbacks need isolated service checks. |
| Deferred deep-link / push prompts across tabs | `pending_external_prompts_stay_owned_by_their_session_tabs` checks ownership. `deferred_prompt_dispatch_waits_for_ready_session_and_preserves_live_draft` injects readiness, invokes the local dispatch seam and checks one-shot intent plus draft/selection preservation | Direct mocked dispatch is not a real connection pump or server receipt. |
| Deep-link parser and cold/warm dispatch | `offline_parser_fixtures_do_not_install_global_url_channels`, `cold_signed_out_links_never_queue_prompts_or_create_tabs`, `warm_links_reuse_active_and_parked_sessions_and_replace_pending_prompt` | Direct parse/dispatch only. OS URL registration, pre-install cold-start buffering, and actual external URL delivery are not tested. |
| APNs foreground/token/open/reply | `offline_token_and_foreground_are_local_only_even_with_account`, `mocked_connected_and_processing_inline_replies_preserve_draft`, `offline_disconnected_reply_waits_and_parked_session_is_reused` | Fake push events only. Notification permission, APNs entitlement/token registration, real badge reset, and actionable notification delivery require a device/service run. |
| Live Activity / Dynamic Island | Existing `live_state_tracks_activity` tests derive a pure state value | Native widget donation/start/update/end and background timing need native bridge/device tests. |
| Simulated keyboard and text input | `seeded_unicode_handler_sequences`, `marked_selection_uses_inserted_text_not_unicode_prefix`, `return_key_submits_not_inserts`, `keyboard_config_reaches_platform` exercise GPUI input/model contracts | GPUI test-platform configuration is not UIKit keyboard proof. Native keyboard layout, secure entry, autocorrection UI, IME, dictation, hardware keys, and selection handles need device checks. |
| Keyboard inset/gesture overlays | Rename and navigation viewport fixtures check settled simulated geometry, not a native keyboard | Native safe-area/rotation/interactive-dismiss timing and accessibility keyboard activation remain separate requirements. |
| Share sheet, clipboard, haptics, OS index | Existing fixture tests may record local intent or inspect haptic counters | Native share presentation, actual clipboard ownership, physical feedback, Spotlight/indexing, and privacy permission behavior are platform requirements, not fixture passes. |

## Guard behavior and maintenance

The normal test `production_event_inventory_matches_reviewed_coverage_ledger`
fails on an unlisted production renderer/handler/control owner, changed event
site counts or control families, stale ledger owners, missing evidence notes,
and stale named-test references. It does not install platform channels, mutate
environment variables, launch services, or bless entries automatically.

For discovery only, explicitly run:

```sh
justrust test -p jcode-mobile dump_interaction_coverage_inventory -- --ignored --nocapture
```

The ignored test prints JSON between `INTERACTION_INVENTORY_BEGIN` and
`INTERACTION_INVENTORY_END`. It writes no files. Review changed functions,
identify actual test assertions and input routes, and then edit the ledger.
A newly added row needs either named evidence with a specific tested-subset
note, or an explicit, interaction-specific gap/device requirement. Placeholder
`REVIEW REQUIRED` notes are rejected by the guard.

Run the guard and its synthetic self-tests after editing:

```sh
justrust test -p jcode-mobile coverage_inventory
```

The self-tests intentionally add new event wiring, a new control family, a new
renderer, empty evidence, a removed owner, and a stale regression name to
in-memory AST/ledger fixtures and assert validation fails. They also verify
that comments, string literals, and test-only functions/modules are not counted
as production wiring. These are tests of the guard, not mobile UI evidence.

### Static-analysis limits

- Renderer discovery uses `render` / `render_*` names and known GPUI element
  return types, including `impl IntoElement`. New naming/type/helper conventions
  require extending the scanner rather than assuming automatic detection.
- Counts are static call-site counts per file/function/impl owner, not individual
  runtime controls. Loops and conditional branches can create many instances
  from a single site. Both iOS and desktop source branches are inventoried even
  on Linux, so the ledger is a target-union view.
- Literal `id`/`debug_selector` values, format-string and tuple ID families, and
  the known `pill`/`outline_button`/`round_button`/nonempty-`row` helper call
  families are recorded.
  Arbitrary expressions are explicitly marked dynamic. A renamed variable can
  require review even if runtime behavior is unchanged.
- Replacing one callback with another while preserving method/family counts can
  escape structural drift detection. Semantic changes still need review/tests.
- Macro expansion, generated code, Rust dependency internals, Swift/Objective-C
  event registration, call-graph reachability and arbitrary UI builder helpers
  are not inferred. New helper conventions need corresponding discovery logic
  and guard self-tests. Native services remain listed above even when they do
  not expose Rust `on_*` calls.
- The source module graph is followed, not every detached `.rs` file on disk.
  External test files are parsed only to validate regression references. A file
  absent from the application module graph is not a production renderer.
- A syntactically present named test is not evidence that it passed in the
  current environment. Build/test results must be reported separately.

### Full-suite checkpoint before additional local regressions

The complete headless matrix at the earlier checkpoint passed **209 tests in each of eight configurations**,
**1,672 passing executions**, with this ledger guard enabled and no filters/skips.
The only ignored test was the opt-in read-only discovery dump. Final receipt:
`20261106-014504189-545062`. Binary/test Clippy also passed, receipt
`20261106-014128835-499822` (warnings remain). See `MOBILE_FUZZING.md` for
raw-corpus replay, minimized model-sheet click-through evidence, and fixture timing
boundaries. This acceptance used local GPUI overrides and does not clear the
explicit native/service/visual gaps above.

### Additional local findings after that checkpoint

Continuing the explicit local-gap review found directory-sheet, Git-panel and
tab-menu click-through as well as stale text-selection dragging after a release
outside the field. These are additional real interaction bugs, not evidence
that the earlier finite campaign was exhaustive. Directory/Git/tab-menu ownership
regressions passed all eight configurations (three tests per configuration,
phone widths 320 and 390), receipt `20261106-015441426-663809`. Removing the
directory/Git fixes made the final two corresponding regressions fail again,
receipt `20261106-015455664-666726`. Initial uncorrected modal ownership failed
all three tests, receipt `20261106-015148286-632315`.

Additional focused coverage includes connection-phase status text and bounded
phone/landscape presentation; rendered dictation cancellation across synthetic
start/busy flags; offline email/code submit boundaries; actual pointer-focused
composer/search/directory/onboarding editing; and standalone rendered software
keyboard callbacks. A fresh complete matrix now validates these integrated
changes: **224 tests passed in each of eight configurations, 1,792 passing
executions**, with zero failures and zero filtered tests. Only the read-only
inventory discovery dump is ignored. The first receipt is
`20261106-020356082-743189` and the final receipt is
`20261106-020744417-771073`. The campaign took 263.4 seconds end-to-end.
All eight runs include the reviewed inventory guard. This is bounded headless
GPUI acceptance, not a claim of every possible mobile interaction or native
service behavior. Hosted builds remained unavailable through the documented
billing-route 404, so these runs used justrust normal local fallback with local
GPUI overrides.

Focused acceptance receipts for this expansion:

- Input field/pointer workflows: six tests in each of eight configurations
  (48 executions), receipt `20261106-020254122-734308`. Outside-release selection
  first failed in `20261106-015514233-671957` before the minimized fix.
- Local dictation/submit controls: two tests per configuration (16 executions),
  receipt `20261106-020008031-709373`. Submit assertions cover the offline
  boundary, not actual email/code validation or provider readiness.
- Software keyboard: five tests per configuration (40 executions), receipt
  `20261106-020317134-738668`, including three rendered-pointer tests.
- Expanded four-seed journey model, including ready/not-ready deferred sends:
  receipt `20261106-015419890-659361` (1,024 generated model actions).
- Shared core: 55 tests passed in `20261106-020432636-748202`.
- Binary/test Clippy passed in `20261106-020404988-744276`; warnings remain.

Standalone software-keyboard tests use fixed renderer styling. Repeating them
under the eight environment configurations is not evidence that Dynamic Type,
Reduce Motion or appearance visually changes that keyboard. App-level layout
fixtures and native UIKit keyboard acceptance remain distinct.

### Follow-up timing, motion and keyboard bridge hypotheses

The next local-gap iteration found additional concrete issues:

- The onboarding donut ignored Reduce Motion and continuously requested frames.
  Its painter now freezes autonomous orientation/frame requests under that
  preference while still accepting explicit user rotation. Rendered cancellation,
  outside-release and competing-contact tests also pass. Focused matrix: 12 tests
  per configuration, receipt `20261106-021314214-813822`.
- The voice preview replayed every elapsed 1/120-second step, with unbounded work
  after suspension and an f32 increment stall at long uptime. Bounded periodic
  integer ticks now reconstruct only the current cycle. The standalone preview
  also initializes and respects Reduce Motion without microphone access. Clock
  red receipt `20261106-021144839-800433`; motion red receipt
  `20261106-021557860-836994`; final eight-test focused matrix receipt
  `20261106-021756964-853344`.
- Real rendered keyboard-to-app tests exposed drawer paint ordering: its overlay
  covered the simulated keyboard, so search and transfer keys did not type.
  Drawing the keyboard above app overlays fixes the same user-visible behavior
  that standalone keyboard callback tests could not detect. Original red receipt
  `20261106-021856673-861699` had exactly those two bridge failures.

The actual corner-mask paint vertices additionally passed independent symmetry,
arc-radius, area and viewport assertions over 1,024 seeded translated viewports,
receipt `20261106-021246538-808010`. This is geometry evidence, not GPU/pixel
acceptance. The newly partial preview owners still have explicit visual gaps.
The three gap-only owners are native URL/push/startup channel installation,
not an assertion that all other interactions are fully covered.

The seven bridge workflows passed the full default and forced-keyboard matrices,
112 behavioral executions total: final receipts `20261106-022518411-913654` and
`20261106-022540249-917550`. Explicit keyboard disable was checked separately
(`20261106-022521554-914242`); its early-return guards are skips, not interaction
coverage. Return intent and unrelated Unicode drafts are asserted across all
focused editors, including transient rename, transfer and Apple-link email.

An apparent horizontal Apple action overflow was isolated to the seeded Settings
push still moving. Tests settle only that presentation after its first render,
then retain full physical bounds assertions and real scrolling to expose fields.
No speculative parent-sizing change was made.

The earlier 224-test result was a checkpoint, not acceptance of newer sources.
Fresh integration validation below was required for these changes.
The first fresh attempt (`866027ojsx`) caught only inventory drift while another
session extracted shared composer/suggestion renderers and improved neighboring
panels and synced-row refresh stability. Those seven changed owner shapes were
reviewed, not automatically blessed: the ledger records shared composer and
suggestion helper owners, precise neighboring-panel geometry/inertness evidence
and fake refresh ordering/status-layout evidence. The existing scanner guard
passed 4 tests with 1 discovery test ignored (`3021063m81`).

The next full run (`330321c861`, receipt `20261106-023530624-1026313`)
finished with 251 passed, 2 failed and 1 ignored. Both failures were investigated:

- The code-entry fixture focused its editor and immediately touched Use other
  email while the keyboard inset was still moving. Only that seeded inset is
  settled now; real down/up events and state assertions remain unchanged. The
  same deterministic scheduler campaign failed at seed 42 before the fix
  (`20261106-023749289-1053482`) and passed seeds 42 through 169 afterward
  (`20261106-024210250-1108090`). All seven account tests also passed eight cells.
- The faithful neighboring preview added an inert hit-test shield that swallowed
  wheel cancellation when a swipe crossed into the revealed panel. Its shield
  now forwards wheel movement, cancellation and Ended to the shared panel handler
  and stops propagation. The original strict cancellation regression passes,
  and a new regression asserts exactly one movement delta and an immediate
  Ended commit rather than an eventual idle timeout. Three preview regressions
  passed all eight cells (`7745092gl3`); source remains inert to editor/tool taps.

Concurrent performance changes added a parsed-markdown renderer helper and
windowed-transcript reference-geometry tests. These are recorded as partial
state/layout evidence, not pixel equivalence or native scroll acceptance. The
newly compiled inventory guard passed 4 tests with 1 discovery ignored, receipt
`20261106-024332312-1126874`.

### Final integrated configuration acceptance

The complete matrix passed on November 6, 2026: **276 tests in each of eight
configurations, 2,208 passing executions**, zero failures and zero filtered
tests. Each cell ignored the read-only inventory dump and seven opt-in timing
benchmarks; those are not behavioral passes. Task `153022kk55` finished in
317.69 seconds, first receipt `20261106-024913084-1183937`, final receipt
`20261106-025352472-1220505`. The matrix includes dark/light appearance,
Reduce Motion off/on and text scales 1.0/1.6. Shared-core tests also passed all
55 tests, receipt `20261106-025152571-1205014`.

The final source integration is `11525ca` plus the behavior-identical measured
height map type-alias/lint cleanup `afd9271`. Earlier canceled and server-reload
interrupted matrix attempts are not counted. These results establish the
asserted offline handler/state/layout outcomes, not exhaustive possible
interactions, device pixels, live services or actual UIKit acceptance.

The final maximum bounded raw-touch replay also passed, seed 42 through 49 at
256 cases per seed: **2,048 cases, 3,056 contacts and 9,192 raw events**.
Task `4111690iyd`, receipt `20261106-025331205-1217597`, completed in
129.34 seconds. This is one focused campaign test (283 other tests filtered),
not another full-suite run. Final explicit binary/test Clippy passed with
existing warnings, receipt `20261106-025444073-1226367`. Native/provider/pixel
acceptance remains the separate pending checklist.

### Initial validation receipt

The coordinator ran the inventory guard and synthetic self-tests successfully:
4 passed, 1 discovery test ignored, receipt `20261106-012640436-388875`.
The eight focused composer/header regressions passed separately in receipt
`20261106-012754853-398199`. These receipts are bounded validation evidence,
not a claim that all native/service gaps or every interaction sequence passed.
