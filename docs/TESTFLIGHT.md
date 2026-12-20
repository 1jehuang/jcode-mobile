# TestFlight release record

## Build 1797797346, Doom Scroll Mode, December 20, 2026 (UTC)

- **Signed for internal testing.**
- Signed Mobile `0c6287281295bdd7c30cdd629286fa823ec09b6e` on `69d1251`, development `7a8833e`, `8cc5be3` and `c8c9cb3`. Jcode iOS dependency `82d8f134e5690393aa18b19a3889d1a6fd695277`. JcodeTestFlightOrdinal `103`. Managed build `20261220-201110647-15`, stamp `20261220-2007+0c628728`. IPA SHA-256 `c37c3a0bc51fadf8e3506dd9e12c9bd19e400a374b0a2fc093b19d1846459c39`.
- Hold a message and choose **Doom Scroll Mode**. Swipe down for the next open conversation and up for the previous one. The order spans workspaces, skips blank editors and stays stable while browsing. Tap **Done** or hold a message again to exit.
- Locked workspace tests: 1,242 passed on the signed source, 1,263 on the integrated development rerun and 1,270 with pending outbox and voice work. Each had 22 ignored. A time-sensitive SSH refill assertion on development passed separately and on the full rerun. All 31 review, queue and preview checks and the 66 signed-source raw-touch checks passed in each of eight appearance, text size and Reduce Motion settings.
- Verified both source archives, four signatures, three distribution profiles, 40 SHA-256 resource seals and matching arm64 symbols.

## Build 1797795346, queued messages and ink, December 20, 2026 (UTC)

- **Internal only.** At 20:02:57 UTC Apple confirmed a `COMPLETE` upload for iOS 1.0 build `7c52ad83-0e5e-4931-8f5a-cc57435e5373`, `VALID`, unexpired and `IN_BETA_TESTING`. One internal group and no external groups. External state `READY_FOR_BETA_SUBMISSION`. The next ordinal advanced to `103`. No public submission.
- At 20:05:13 UTC the managed watcher posted Discord message `1584300665973252149`. Readback matched the reviewed internal-only text with no mentions or join link. All five PNGs matched byte for byte. Discord padded only the empty metadata in each of the three MP4s. The H.264 payloads, all 268 decoded frames and their timestamps matched.
- Signed Mobile `69d1251cdbe8bb141ac7f62063c0ced3bf9985c0` on `739fe5c`, development `470169e`, `6aac7f3`, `c614cc4`, `7c160f4` and `a2335c0`. Jcode iOS dependency `82d8f134e5690393aa18b19a3889d1a6fd695277`. JcodeTestFlightOrdinal `102`. Managed build `20261220-193620366-16`, stamp `20261220-1932+69d1251c`. IPA SHA-256 `67c1e22090c3419f8a28a76680d47ad38f8f49c44dcfb4a6dfbba4382d131553`.
- Swipe left on a waiting Q row and lift to take just that message and its attachments back to the editor. An existing draft is never overwritten. Computer and Direct Cloud messages must still be waiting on the phone. An acknowledged SDK follow-up requires a matching withdrawal receipt. No delay was added to sending.
- Ink frames track the visible photo, including when zoomed or panned. Waveform strokes have different curves, leans and tapers. The minimap remains directly below the grouped tabs.
- Verified both archives, four signatures, 40 resource seals, three distribution profiles and matching arm64 symbols. Locked hosted workspace: 1,231 passed on the signed source, 1,253 on development and 1,260 with concurrent outbox and voice edits. Each had 22 ignored. The signed suite also passed serially without retries. Loopback and GPUI tests do not verify physical device haptics or live network timing.
- Eight paired Linux GPUI phone previews against #101 passed duplicate capture and replay. Five stills compare prompt and reply photos, light and dark voice strokes with identical audio, and the quiet microphone. The two 80-frame clips show a swipe with and without a photo. The 108-frame clip shows zoom, pan and return to fit. These are synthetic previews, not device captures.

## Build 1797794884, faster Common repos and forks, December 20, 2026 (UTC)

- **Internal only.** At 19:34:45 UTC Apple confirmed a `COMPLETE` upload for iOS 1.0 build `698327e5-c1be-497c-9c3c-84501fd8aec7`, `VALID`, unexpired and `IN_BETA_TESTING`. One internal group and zero external groups. External state `READY_FOR_BETA_SUBMISSION`. No public submission.
- At 19:35:11 UTC the managed watcher posted Discord message `1584293105362804777`. Readback matched the reviewed internal-only wording with no mentions, join link or attachments. Zero visual comparisons: the artwork is unchanged and a scripted preview cannot establish phone or network latency.
- Signed Mobile `739fe5c016a56472462206ba0e58a3a10d6284ee` on `36e93bd`, development `d969725`. Jcode iOS dependency `82d8f134e5690393aa18b19a3889d1a6fd695277`. JcodeTestFlightOrdinal `101`. Managed build `20261220-192837525-16`, stamp `20261220-1925+739fe5c0`. IPA SHA-256 `f9209cc25cd92a72c7398f3da6ef7e954e47f37f563d56ed8788e2ff5043a387`.
- The first editor uses the existing ink renderer's precomputed opening pose. A verified computer history window can arrive with the readiness check. Direct Cloud forks can fetch history during child runtime validation, without showing it before validation succeeds.
- Verified both archives, four signatures, 40 resource seals, three distribution profiles and matching arm64 symbols. Hosted app and core library tests: 1,208 passed on signed source, 1,243 on development and 1,247 with concurrent working changes. The 11 offline report tests passed.
- Worker 258 was verified live. The separate larger first-upload daemon build `574b380b8` was staged and checked on an isolated socket, not activated over running sessions. See [latency measurements](MOBILE_LATENCY_REPORT.md#common-repos-and-forks-december-20-2026-utc) for live reads and paced replay results. No physical iPhone timing was inferred.

## Build 1797793948, workspace tab groups, December 20, 2026 (UTC)

- **Internal only.** At 19:26:36 UTC Apple confirmed a `COMPLETE` upload for iOS 1.0 build `def67ac4-b73c-4321-98b4-e293d555feb5`, `VALID`, unexpired and `IN_BETA_TESTING`. One internal group and no external groups. External status `READY_FOR_BETA_SUBMISSION`. The next ordinal advanced to `101`. No public submission.
- At 19:30:11 UTC the managed watcher posted Discord message `1584291850754465854`. Readback matched the reviewed internal-only text with no mentions or join link. The three PNGs matched byte for byte. Discord padded only the MP4's empty metadata block. The H.264 payload, all 90 decoded frames and their timestamps matched.
- Signed Mobile `36e93bda933a981c71c7dafa9b43484df2623d5b` on `963d125`, development `a430595`. Jcode iOS dependency `82d8f134e5690393aa18b19a3889d1a6fd695277`. JcodeTestFlightOrdinal `100`. Managed build `20261220-191303624-15`, stamp `20261220-1910+36e93bda`. IPA SHA-256 `bbc969c672e519b6bded3efc130e23cb8445ccefe40a247392eb06055d3bdfe7`.
- The active workspace expands, the others pack together and one number to the left matches the session map. Within a workspace, switching tabs moves the underline without shifting the bars or number.
- Verified both source archives, four signatures, 40 resource seals, three distribution profiles and matching arm64 symbols. Locked workspace: 1,200 tests passed on signed source, 1,227 on development and 1,231 with concurrent edits, 21 ignored on each. All 45 focused checks passed in eight appearance, text scale and Reduce Motion settings.
- Paired Linux GPUI phone previews against #99 passed duplicate capture and replay. Three stills show dark mode spacing, a new tab and the session map. A 90-frame clip shows the switch to workspace 2 followed by a tap within that group. These are synthetic previews, not device captures.

## Build 1797791127, camera, gallery and file icons, December 20, 2026 (UTC)

- **Internal only.** The upload reached `COMPLETE` at 18:36:42 UTC. At 18:37:28 UTC Apple reported iOS 1.0 build `084863d6-5dc7-499f-84a6-d0aa5e84946f` as `VALID`, unexpired and `IN_BETA_TESTING`. One internal group and no external groups. External status `READY_FOR_BETA_SUBMISSION`. The next ordinal advanced to `100`. No public submission.
- At 18:40:11 UTC the managed watcher posted Discord message `1584279265816612964`. Readback matched the reviewed internal-only text with no join link or mentions. All three PNGs matched byte for byte: the attachment menu, draft file and file in chat history.
- Signed Mobile `963d125d51ec462a2488b536e1f6fe0acd528709` on `1d4b26a`, development `d23f67f`, `31ee398` and `6c5d7cb`. Jcode iOS dependency `82d8f134e5690393aa18b19a3889d1a6fd695277`. JcodeTestFlightOrdinal `99`. Managed build `20261220-182532745-15`, stamp `20261220-1823+963d125d`. IPA SHA-256 `52a7d98feb93318a6d8d113de6e867ada58800cf61047eba047aac0277633bff`.
- The composer **+** opens three icon-only buttons with spoken labels: camera, gallery and Files. Camera and gallery support photos and videos. Other files share a 64 KiB message budget and travel as named text or base64 in the prompt.
- The signed source passed 1,195 tests and development passed 1,224. All 44 focused attachment and media tests passed sequentially. Hit tests covered 320, 390 and 430 pt. Paired Linux GPUI phone previews against #98 matched on replay. Physical iOS camera, gallery and document-provider checks remain outstanding.

## Build 1797790014, session map and voice ink, December 20, 2026 (UTC)

- **Internal only.** At 18:19:50 UTC Apple confirmed a `COMPLETE` upload for iOS 1.0 build `078e9b70-a54f-46da-9443-95dc39785871`, `VALID`, unexpired and `IN_BETA_TESTING`. One internal group and no external groups. External status `READY_FOR_BETA_SUBMISSION`. The next ordinal advanced to `99`. No public submission.
- At 18:20:11 UTC the managed watcher posted Discord message `1584274234845167749`. Readback matched the internal-only copy without a join link or mentions. All five PNGs matched the reviewed bytes.
- Signed Mobile `1d4b26a83a1d4ae7fb5890369320cb1954974c50` on `5bbef16`, development `d2732f8`, `9643193` and `dc4b47f`. Jcode iOS dependency `82d8f134e5690393aa18b19a3889d1a6fd695277`. JcodeTestFlightOrdinal `98`. Managed build `20261220-180847976-15`, stamp `20261220-1806+1d4b26a8`. IPA SHA-256 `21eb63f5989fe1a30a5551101195c959eb771a7375b96b58cc37fa82f0e96c58`.
- The minimap sits below the tab strip on the right. The lower preview bar is gone. Tap the underlined tab to return to the original chat. The microphone waveform uses the same ink as the tabs, with lighter dots for silence.
- Verified both source archives, four signatures, 37 sealed resources, three profiles and matching arm64 symbols. Locked workspace: 1,189 passed on the signed source and 1,218 on development, 21 ignored in each.
- Paired Linux GPUI phone previews against #97 covered the fitted and panned map, quiet microphone and the same synthetic PCM signal in light and dark themes. Duplicate capture and replay passed. These previews do not use a physical microphone or test transcription.

## Build 1797781439, video playback in drafts and conversations, December 20, 2026 (UTC)

- **Internal only.** At 16:00:31 UTC Apple confirmed one `COMPLETE` upload for iOS 1.0 build `5d18123c-dfd7-44e4-b8b9-06ec0e67d3a8`, `VALID`, unexpired and `IN_BETA_TESTING`. One internal group and no external groups. External status `READY_FOR_BETA_SUBMISSION`. The next ordinal advanced to `98`. No public submission.
- At 16:00:12 UTC the managed watcher posted Discord message `1584239004952301679`. Readback confirmed the reviewed internal-only notes without a join link or mentions. The PNG matched byte for byte. Discord replaced only the MP4's empty metadata block with padding. The H.264 payload and all 84 decoded frames and timestamps matched.
- Signed Mobile `5bbef1660659adc9ea42447e52b1d057a41eef01` on `5529c0b`, development `0898ba3`, `186453f` and `8e32689`. Jcode iOS dependency `82d8f134e5690393aa18b19a3889d1a6fd695277`. JcodeTestFlightOrdinal `97`. Managed build `20261220-155130677-15`, stamp `20261220-1541+5bbef166`. IPA SHA-256 `a12bf8be80029c2c0f3aeedf803434f2045917a805815ca7e6beb52a2f563667`.
- Tap a video in a draft, sent prompt or Jcode reply to open the native player. Direct and synced delivery of small clips requires updated Jcode daemons and sync uploaders (`7b57c6343` and `3ed9f7a82`).
- Verified both archives, four signatures, 37 sealed resources, three profiles, matching arm64 symbols, the AVKit dependency and the exported play and close functions. Locked workspace: 1,188 passed, 21 ignored. Duplicate capture and replay against #96 covered the Add and Photos & Videos taps and both chat controls. These shared GPUI previews do not simulate native playback. Physical device playback, audio and seeking remain unverified.

## Build 1797781236, new tabs beside the active tab, December 20, 2026 (UTC)

- **Internal only.** At 15:50:35 UTC Apple confirmed one `COMPLETE` upload for iOS 1.0 build `081252be-66d5-4bfe-848f-bdaa24799a83`, `VALID`, unexpired and `IN_BETA_TESTING`. One internal group and no external groups. External status `READY_FOR_BETA_SUBMISSION`. The next ordinal advanced to `97`. No public submission.
- At 15:55:05 UTC the managed watcher posted Discord message `1584237716441403513`. Readback matched the internal-only notes without a join link or mentions. Both PNGs matched the reviewed bytes: the new tab number and its position on the reopened map.
- Signed Mobile `5529c0b95f5f6ba6d981bbe88f91950d04a36a3a` on `b7a5f75`, development `486c908`. Jcode iOS dependency `82d8f134e5690393aa18b19a3889d1a6fd695277`. JcodeTestFlightOrdinal `96`. Managed build `20261220-154206374-16`, stamp `20261220-1534+5529c0b9`. IPA SHA-256 `f94b42ce8227513150fadfed5b42f2a1f594b66dff3d28541c9093b4b3c802ad`.
- The top **+** in chat and on the map opens a new tab immediately to the right of the active tab in the same workspace. A phone tab beside a linked window does not create a desktop window. A map preview does not change the insertion point.
- Verified both archives, four signatures, 36 sealed resources, three profiles and matching arm64 symbols. The locked workspace passed 1,184 tests on the signed source and 1,206 on development. Regression checks covered repeated taps, neighbor order after laptop sync and close, Cloud routing and draft restoration.
- Both header and reopened map comparisons against #95 matched on duplicate capture and independent replay. Mobile tooling `e4a82f9` with compositor `5f7e825` reproduced both reviewed PNGs. These are Linux GPUI phone previews using synthetic conversations, not physical device screenshots.

## Build 1797780730, pinned prompt blur, December 20, 2026 (UTC)

- **Internal only.** At 15:41:20 UTC Apple confirmed a `COMPLETE` upload for iOS 1.0 build `45669934-6a7b-4c58-b22a-5d7e83c460bc`, `VALID`, unexpired and `IN_BETA_TESTING`. One internal group and no external groups. External status `READY_FOR_BETA_SUBMISSION`. The next ordinal advanced to `96`. No public submission.
- At 15:45:11 UTC the managed watcher posted Discord message `1584235224995332189`. Readback confirmed the internal-only copy with no join link or mentions. The four embedded PNGs matched the reviewed bytes: text and photos in dark and light modes.
- Signed Mobile `b7a5f75c6dbfc78543addb179816548630952f15` on `22523f0`, development `42d53cf`. Jcode iOS dependency `82d8f134e5690393aa18b19a3889d1a6fd695277`. JcodeTestFlightOrdinal `95`. Managed build `20261220-153312876-15`, stamp `20261220-1531+b7a5f75c`. IPA SHA-256 `e5899eb393d1871b3f2eed1b1cbdc57996772b114e40670095f31dbc2b4327b5`.
- The backdrop stays fully blurred for eight points below the pinned prompt, then fades over sixteen points. The blur stops before an incoming prompt or the inline continuation. The tap area and composer are unchanged.
- Verified both archives, four signatures, 36 sealed resources, three profiles and matching arm64 symbols. All four comparisons against #94 passed duplicate capture and replay. Narrow screens and 1.3× text were checked separately. These were Linux GPUI phone previews, not a physical iPhone.
- Locked workspace: 1,182 tests passed on the signed source, 1,204 on clean development and 1,217 with concurrent work integrated (21 ignored each). The signed suite passed serially after a transient SSH disconnect assertion in parallel. The original renderer failed the new check three points below the card.

## Build 1797779565, full-screen draft photos, December 20, 2026 (UTC)

- **Internal only.** At 15:31:56 UTC Apple confirmed one `COMPLETE` upload for iOS 1.0 build `2cf1fec6-e71b-492f-863e-3be01eeb246a`, `VALID`, unexpired and `IN_BETA_TESTING`. One internal group and no external groups. External status `READY_FOR_BETA_SUBMISSION`. No public submission.
- At 15:35:12 UTC the managed watcher posted Discord message `1584232714633093150`. Readback confirmed one internal notice with the reviewed text, no join link or mentions, and six byte-identical PNGs: portrait, landscape, zoom, pan, return to fit and confirmed account control.
- Signed Mobile `22523f0fef145348ec7322c45284c577188a6021` on `e3ade93` and `245d064`. Jcode iOS dependency `82d8f134e5690393aa18b19a3889d1a6fd695277`. JcodeTestFlightOrdinal `94`. Managed build `20261220-151435165-15`, stamp `20261220-1512+22523f0f`. IPA SHA-256 `d26e1a8f5f56a2542eb6a700a1f8f05ec26ca39e7edc9058e68cc3eb7d462a5d`.
- Tap a draft photo to see the entire image. Tap or pinch to zoom, drag to pan and tap to fit. Done returns to the caption and attachments. A confirmed `/model auto-account` command clears its pending card without waiting for a transcript echo. Ordinary prompts still wait for their echo.
- Verified the two archives, four signatures, 36 sealed resources, three profiles and matching arm64 symbols. Locked signed source: 905 app tests and 277 core tests passed. Linux GPUI phone previews use synthetic inputs, not a physical iPhone or an actual account.

## Build 1797777906, Markdown, photo captions and the pinned prompt, December 20, 2026 (UTC)

- **Internal only.** At 15:01:09 UTC Apple confirmed one `COMPLETE` upload for iOS 1.0 build `ec0d2e10-395b-4cdc-b61a-3fa1d998e42c`, `VALID`, unexpired and `IN_BETA_TESTING`. One internal group and no external groups. External status `READY_FOR_BETA_SUBMISSION`. The next ordinal advanced to `94`. No public submission.
- At 15:05:12 UTC the managed watcher posted Discord message `1584225164332236861`. Readback confirmed one internal notice with the reviewed wording, no join link and eight byte-identical comparison PNGs: Markdown, tables and code, prompt photos, reply photos, generated captions, paired labels, and the pinned prompt in dark and light modes.
- Signed Mobile `245d0649457506a4607a07f1f6fc0bc02fd8b3dd` on `c69c67c`, development `c020228` and `4fe76d0`. Jcode iOS dependency `82d8f134e5690393aa18b19a3889d1a6fd695277`. JcodeTestFlightOrdinal `93`. Managed build `20261220-145104326-15`, stamp `20261220-1444+245d0649`. IPA SHA-256 `18001f3e145dd7ede1a5c39e65d5cb280204e0668bcf1bc8204e2a238613fbf7`.
- Replies render headings, nested checklists, quotes, links, tables and fenced code. Short captions stay on one line, four points from the image. A continuous blur replaces the stripe under the pinned prompt. Long replies remain separate from labels.
- Verified the archives, four signatures, 36 sealed resources, three profiles and matching arm64 symbols. Locked workspace: 1,178 passed on the signed source, 1,192 on clean development and 1,207 with the integrated microphone changes and working overlay. An intermittent transport-close test passed alone and in a full rerun. GPUI phone previews used synthetic conversations, not a physical iPhone.
- Eight comparisons use identical synthetic inputs on both signed sources. Each crop matched on duplicate capture and independent replay. At 2× the bright margin beneath the pinned question no longer dips to near black. Also checked narrow and wide layouts and enlarged type. The reviewed cards were reproduced with website compositor `52474bb`.

## Build 1797777613, quick mic undo and earlier audio capture, December 20, 2026 (UTC)

- **Internal only.** At 14:50:37 UTC Apple confirmed one `COMPLETE` upload for iOS 1.0 build `1aea0fc1-66c8-4978-9990-18c7de9f7006`, `VALID`, unexpired and `IN_BETA_TESTING`. One internal group and no external groups. External status `READY_FOR_BETA_SUBMISSION`. No public submission. The signed ordinal was `92` and the next advanced to `93`.
- The managed watcher's single Discord message `1584221370940792904` at 14:50:08 UTC matched the reviewed text and internal-only label on readback. No join link or attachments. Zero comparisons: stills cannot show the half-second undo, whether a segment was discarded, the arrival of audio or a recorder handoff.
- Return to 16 visible points or less within 500 ms of crossing START to dismiss the mic without sending. This works during startup and when the phone delivers the return only on lift. Earlier sends, draft edits and attachments survive. An ordinary lift still sends. A later reversal still supports repeated dictation.
- Signed Mobile `c69c67ca82a4e62ac82c622a1ec0eb66a06183fc` on `95a2b82`, main `4b0a6bd`. Jcode iOS dependency `82d8f134e5690393aa18b19a3889d1a6fd695277`. Managed build `20261220-144348426-16`, stamp `20261220-1439+c69c67ca`. IPA SHA-256 `6f5c25140930763a6b81c0c177f03ad5d6871d1480294fa688c9fdbc266fb56f`. Verified both archives, four signatures, 36 resource seals, three profiles and matching arm64 symbols.
- Locked workspace: 1,167 passed on the signed source (22 ignored), 1,204 on clean main and 1,207 with local changes (21 ignored each). The last suite passed unfiltered on rerun after a timing assertion in the unchanged SSH refill test. The iOS target check passed. The original quick-return regressions failed on #90.
- In 50 trials per version, the paced Audio Queue model reduced median queue-start to first retained buffer from 10.109 to 5.124 ms, with 50 ms relay framing unchanged. On an isolated 48 kHz Linux monitor, median simulated swipe to first retained input fell from 2,042 to 85 ms including 50 ms of finger travel (25 trials per version). All 225 virtual captures preserved the input. Neither benchmark measures physical iPhone startup. See [device timing](LIVE_VOICE.md#checking-latency).

## Build 1797776622, sharp inline images and focused workspace tabs, December 20, 2026 (UTC)

- **Internal only.** At 14:40:23 UTC Apple confirmed one `COMPLETE` upload for iOS 1.0 build `42e517a7-289c-418d-9f1a-2b74a05aec5f`, `VALID`, unexpired and `IN_BETA_TESTING`. One internal group and no external groups. External status `READY_FOR_BETA_SUBMISSION`. No public submission. The next ordinal advanced to `92`.
- The managed watcher posted Discord message `1584218867822104576` at 14:40:11 UTC. Readback confirmed a single internal announcement with the reviewed notes and no join link. All six PNGs matched byte for byte: first fit, return to fit, caption cleanup, focused tab, second workspace and session map.
- Visible reply images load display-scale detail without a pinch. Returning to fit keeps that detail. The map and compact tiles do not start large decodes. Generated tool image labels no longer separate the picture from its caption. Real prose and prompt numbers stay intact.
- The selected tab alone shows its one-based position in its workspace. Other bars and working dots are dimmed. Chat and the map use the same header.
- Signed Mobile `95a2b82a35fcac01b79d19c154dcf65ec41d7c2a` on `c84ad12`, development `304ce12`. Jcode iOS dependency `82d8f134e5690393aa18b19a3889d1a6fd695277`. JcodeTestFlightOrdinal `91`. Managed build `20261220-142906786-15`, stamp `20261220-1427+95a2b82a`. IPA SHA-256 `5b154d25f4d18259f0b467c902598c4a02eedabc75369119992a3a8a837ff5dd`.
- Verified both source archives, four signatures, 36 resource seals, three profiles and matching arm64 symbols. Locked workspace: 1,155 passed on the signed source, 1,181 on clean development and 1,184 with the working overlay, 21 ignored each. An intermittent SSH-close assertion affected a concurrent crash-hook check on the first run. Both passed in isolation and in the full rerun.
- Linux GPUI previews used synthetic chats. The fitted image crop matched pixel for pixel before and after zooming. The caption moved up 120 pixels without changing its text or rendering. No physical iPhone test.

## Build 1797775002, earlier speech previews, December 20, 2026 (UTC)

- **Internal only.** At 14:05:50 UTC Apple confirmed one `COMPLETE` upload for iOS 1.0 build `34d1ca03-4b13-49aa-b711-3d82c95e60c2`, `VALID`, unexpired and `IN_BETA_TESTING`. One internal group and no external groups. No public submission. The signed ordinal was `90` and the next advanced to `91`.
- The managed watcher's single Discord message `1584210057460187280` at 14:05:10 UTC matched the staged notes and internal-only label. No join link or attachments. Zero comparisons: first-word, correction and microphone stop timing cannot be demonstrated by stills of the unchanged controls.
- iOS streams samples from the microphone instead of waiting on file writes when direct input is supported. On iOS 26 or later an installed English dictation model can preview words while the cloud connects. Updates wake the editor directly. Release requests stop immediately. Only the final cloud result can auto-send.
- Signed Mobile `c84ad12ac05bf73d148a4bcf7d22a199772d383e` on `af3a5e8`, main `fbc8873`. Jcode iOS dependency `82d8f134e5690393aa18b19a3889d1a6fd695277`. Managed build `20261220-135852565-15`, stamp `20261220-1354+c84ad12a`. IPA SHA-256 `adef0bf318a54b90369f63ae30898aff0088b79a955460a9de801c6e61c4326f`. Verified both archives, four signatures, 36 resource seals, three profiles, matching arm64 symbols, native queue imports, three preview exports and 39 weak Speech imports.
- Locked workspace: 1,148 tests passed on signed source, 1,174 on clean main and 1,177 with the working overlay, 21 ignored each. The old editor failed the no-timer-tick test. The new editor passed it, along with callback, cancellation, stop-tail and final-only delivery checks. Swift host tests used synthetic inputs.
- Two real relay probes used the same 3.87-second generated sentence. First words took 1.96 s with the shared transport and 1.98 s via the revised Linux mobile capture path. The latter matched all five target words and took 167 ms from stop to final. These are not iPhone timings or a cloud speedup. The device preview is designed to avoid waiting for that first cloud response. No physical iPhone test.

## Build 1797773706, session bars, lighter overlays and plain elapsed time, December 20, 2026 (UTC)

- **Internal only.** At 13:49:35 UTC Apple confirmed one `COMPLETE` upload for iOS 1.0 build `23f0f8a6-babd-49d1-a0f3-dbfe23f45689`, `VALID`, unexpired and `IN_BETA_TESTING`. One internal group, no external groups. External status `READY_FOR_BETA_SUBMISSION`. No public submission.
- At 13:50:11 UTC, the managed watcher's single Discord message `1584206287095206019` matched the internal-only label and reviewed notes, with no join link. All six comparison images matched the reviewed bytes: chat tabs, map tabs, phase progress, input, pinned todo and elapsed time.
- Tab height reflects total transcript size, not remaining context. Wider bars mark the current workspace. Progress runs from red through amber to green and matches the pinned phase bar. The underline marks selection and a separate dot shows activity.
- Scrolling text shows through the pinned plan and message field a little more. The status line shows elapsed time without a prefix. It prefers the turn start and otherwise counts time observed on the phone.
- Signed Mobile `af3a5e861197c9284160f8cef5f049d6026a2e63` on `400a044`. Jcode iOS dependency `82d8f134e5690393aa18b19a3889d1a6fd695277`. JcodeTestFlightOrdinal `89`. Managed build `20261220-134058956-15`, stamp `20261220-1334+af3a5e86`. IPA SHA-256 `d52f0eaaa121bc75da8abdef7dc56a0867a513ed8298d9f7931c45d8753ce926`.
- Verified both archives, four signatures, 36 resource seals, three distribution profiles and matching arm64 symbols. Locked workspace tests: 1,134 passed on signed source and 1,160 on clean main `45a8986`, 21 ignored on each. Another 48 focused tests passed in the working checkout. Dark and light Linux GPUI previews used synthetic chats, not a physical iPhone.

## Build 1797773356, session map, voice readiness and dev count, December 20, 2026 (UTC)

- **Internal only.** At 13:40:26 UTC Apple confirmed one `COMPLETE` upload for iOS 1.0 build `8c217196-8383-4009-bdf8-cddf1084bb2e`, `VALID`, unexpired and `IN_BETA_TESTING`. One internal group, no external groups. No public submission.
- The managed watcher posted Discord message `1584205026266714172` at 13:45:11 UTC. Readback confirmed the reviewed notes, internal-only label and no join link. All three Linux GPUI comparisons matched byte for byte: the fitted map, the panned map and the `dev (#88)` label.
- Signed Mobile `400a044b1491b8512863cb7d61d100f4efbf1169` on `e27d008`. Jcode iOS dependency `432e47be38b645ffeebda89d66b9e3cbd2d7f017`. JcodeTestFlightOrdinal `88`. Managed build `20261220-133038776-16`, stamp `20261220-1326+400a044b`. IPA SHA-256 `887a69864c6ca9eb9a98ac54d6b908ba4e311668aece98221d41253be5fea574`.
- Confirmed 87 valid iOS builds before signing. The next ordinal advanced from 88 to 89 after processing. Verified the signed ordinal and full Apple build ID, both source archives, four signatures, 36 resource seals, three distribution profiles and matching arm64 symbols. Locked workspace tests: 1,126 passed on the signed source and 1,152 on clean main `16a6e2d`, 21 ignored on each.
- Tabs stay at the top of the session map. Preview controls and Done sit beside a live minimap that follows pan and zoom. Blank chats show `dev (#88)`. At the swipe threshold, a free iOS recorder now gets its start request directly and signals readiness only after recording begins. No physical iPhone timing measurement.

## Build 1797771830, faster new sessions and common repos, December 20, 2026 (UTC)

- **Internal only.** At 13:15:46 UTC Apple confirmed one `COMPLETE` upload for iOS 1.0 build `c25765a6-210c-4f50-9878-e715a03bbe22`, `VALID`, unexpired and `IN_BETA_TESTING`. One internal group, no external groups. No public submission.
- The managed watcher announced the build at 13:20:11 UTC. Discord message `1584198735527804979` matched the reviewed notes, internal label and all three Linux GPUI comparisons byte for byte: common repos, the computer draft and folder paging. No join link.
- New tabs put up to four frequent projects ahead of account limits and live chats, with additional folders loaded on demand. Start opens a new chat on a supported linked computer without discarding the draft or attachments. Other computer folders retain Resume.
- Signed Mobile `e27d008a112c0e1ae88e31c9a67b8af4f9e35cb6` on `f36ce2d`. Jcode iOS dependency `432e47be38b645ffeebda89d66b9e3cbd2d7f017`. Managed build `20261220-130717126-15`, stamp `20261220-1303+e27d008a`. IPA SHA-256 `cbd04e36c7a249e7fb73310193afd875e72b8baac575d5f2bb7d80e553bfc086`.
- Both source archives, four signatures, 36 resource seals, three distribution profiles and the matching arm64 symbol UUID were verified. Locked workspace tests: 1,114 passed on the signed source, 1,140 on the clean development integration and 1,150 in the working checkout, with 21 ignored on each.
- In Linux probes the first GPUI draw with 500 folders took 4.16 ms instead of 93.38 ms. One prepared Cloud session was send-ready in 302 ms after 1.4 s of background preparation versus 1,205 ms without it. No physical iPhone timing measurement.

## Build 1797770610, swipe-to-talk startup, December 20, 2026 (UTC)

- **Internal only.** At 12:49:44 UTC Apple confirmed one `COMPLETE` upload for iOS 1.0 build `e10ef6e2-1bcb-4871-ab11-4cc4656d4178`, `VALID`, unexpired and `IN_BETA_TESTING`. One internal group, no external groups. No public submission.
- An upward pull on the input line prepares an inactive iOS recorder. Permission and capture still wait for the same swipe distance. The first relay connection now overlaps audio collection, and the waveform checks for sound earlier. The managed watcher's internal Discord message `1584191183784251523` matched the staged copy at 12:50:11 UTC, without a join link or attachments. Zero comparisons: a still cannot show timing.
- Signed Mobile `f36ce2de9aaa28a68694fb4c4f2db125ae019b99` on `b47a1e6`. Jcode iOS dependency `432e47be38b645ffeebda89d66b9e3cbd2d7f017`. Managed build `20261220-124356386-16`, stamp `20261220-1243+f36ce2de`. IPA SHA-256 `8cc3ee9ab7f657ec8945f3f6bdbe8320c1e144223c6e95494adb3afe79a559aa`. Verified both source archives, all four signatures, 36 resource seals, three distribution profiles and matching arm64 symbols.
- Locked workspace tests: 1,104 passed on signed source and 1,117 on main `5d31187`, with 20 ignored in each. The working checkout passed 132 voice tests. Simulated tests covered the swipe threshold, cancellation, immediate and 16 ms feedback checks, handshake ordering and sample integrity. No physical iPhone timing measurement.

## Build 1797709440, interactive diagrams, December 19, 2026 (UTC)

- **Internal only.** Apple confirmed one completed upload, iOS 1.0 build `7b1757d0-ff13-4515-af4b-1b403b5f7e26`, `VALID`, unexpired and `IN_BETA_TESTING` at 19:59:09 UTC. One internal group, no external groups. No public submission.
- Interactive diagrams now appear in chat. Tap a preview to explore it full screen, then tap Done to return to the conversation. The managed watcher’s internal-only message `1583937007606964307` matched the staged copy at 20:00:10 UTC. No link or attachments. The reader and thumbnail require a native WebView, so the Linux comparison would show neither change.
- Signed Mobile `b47a1e64c3c5171ab8412db515c037869e89d723` on `d063d8e`. Jcode iOS dependency `432e47be38b645ffeebda89d66b9e3cbd2d7f017`. Managed build `20261219-194446815-15`, stamp `20261219-1943+b47a1e64`. IPA SHA-256 `7267e6a44cf8f244640fea5f143be41aef9644ebb80010fed8821919cfd445fe`. All four signatures, 36 resource seals, three distribution profiles, exported reader symbol and arm64 symbol UUID verified.
- The signed source passed 1,095 locked-workspace tests. Mainline integration passed 1,108. A loopback provider exercised the real companion, gateway, tool execution, API stream, history and opt-out reconnect. Android API 35 with lavapipe rendered a captured 23,441-byte diagram, scrolled away and back, switched views, recalculated a memory map and reopened from history. WebKitGTK verified the offline filter and interaction, not UIKit. No physical iPhone test.
- Direct Cloud uses the submission flag. A serverless companion must also carry the per-turn renderer marker through the hosted agent request (Jcode `c7eee1bd8`). Unsupported clients stay opted out.

## Build 1797709088, session navigation and voice photos, December 19, 2026 (UTC)

- **Internal only.** At 19:47:53 UTC Apple confirmed one completed upload for iOS 1.0 build `24a23368-4594-4d50-a94e-9954fbf8fe0b`, `VALID`, unexpired and `IN_BETA_TESTING`. One internal group, no external groups. No public submission or distribution.
- The watcher recorded one internal receipt. Discord message `1583934492366741515` matched the staged summary and internal-only label at 19:50:11 UTC, with no join link.
- At 20:04:20 UTC the managed watcher added 12 matched Linux GPUI phone comparisons in 10 embeds on that same message. All 10 Discord CDN PNGs matched the reviewed bytes. A still could not verify which photos a voice message sent. The 20:05 UTC poll left the edit and original wording unchanged.
- Swipe left on a sidebar tab to close it without deleting history. Branch names appear beside repositories and are searchable. The top-right **+** opens a new session. Map zoom opens the highlighted card, and inserting a laptop neighbor opens an editable draft while the computer confirms creation.
- Transcript blur follows the pinned prompt, jump button and editor edges. Voice sends use the photos attached at gesture start, leaving unrelated text and later photos in the composer.
- Signed Mobile `d063d8e8400da4263d929b432042e3866315767e` on the previous release source, with iOS dependency `272b0b4bbad0f9765919979440532b9c90a93eb4`. Main integration `2a07c91` excludes unrelated work in progress. Managed build `20261219-194105458-15`, stamp `20261219-1936+d063d8e8`, IPA SHA-256 `f4da99dd9dab1f52a70e9f15b3a55ed37657efd908b47eea193580b43b9b7fc8`. Matched both source archives, four signatures, 36 resource seals, three distribution profiles and the arm64 symbol UUID.
- Locked workspace passes: 1,089 on signed source, 1,102 on clean mainline and 1,105 with the working overlay. Ten simulator-driver checks passed. Linux GPUI checks included 167 paired transcript frames, 45 fractional-scale comparisons and navigation on the signed source with synthetic sessions. No physical iPhone test.
- Laptop `3019061d0` passed 186 serial runner and sync tests. The first-upload loopback rechecked presence in 177 ms instead of 5.002 s. The idle shared server completed a non-forced reload and its listener matched the verified executable. The timing is a local fixture result, not device latency.

## Build 1797705560, inline images and laptop gestures, December 19, 2026 (UTC)

- **Internal only.** At 18:49:27 UTC Apple confirmed iOS 1.0 build `0ee0f10e-b4ee-49a8-9a87-bd7da1282491` was `COMPLETE`, `VALID`, unexpired and `IN_BETA_TESTING`. One internal group and no external groups. No public review or distribution.
- The watcher recorded one internal announcement. Discord message `1583919391014260868` matched the combined notes and internal-only label, without a join link.
- At 20:01:31 UTC the managed watcher added 15 matched Linux GPUI phone comparisons covering all 11 announcement items in 10 embeds. All 10 Discord CDN PNGs matched the reviewed bytes. The 20:05 UTC poll left the same message, original wording and edit timestamp unchanged.
- Reply images fit the chat column. Tap to zoom, drag or pinch in place, and tap again to fit. There is no fullscreen viewer or photo-to-draft action. Refreshing history keeps photos on the correct tool card.
- The full `3c15229` release is included. Hold a message to start a separate repo or home session on the named, supported laptop, or fork there. The map pans during the first pinch and accepts insertions at gaps. Tabs fill the header. The drawer opens from the leftmost 10% and dismisses completely.
- Pull up from the composer while reading older messages to record with a taller waveform. The footer separates runtime and machine from model and sign-in method, without email. The purple ink cloud identifies Serverless.
- Rounded number badges sit beside shaped prompts. Queued prompts use colored text. Swarm notices stay compact, confirmed edits show line counts before tokens, and searches show their intent or query. Unresolved citation markers stay out of displayed and copied replies.
- Signed Mobile `db3d4d40a30eab748aac09063ffa2cb928a7161b`, with main image commits `7be8328` and `c8ca02a`. Jcode iOS dependency `272b0b4bbad0f9765919979440532b9c90a93eb4`. Managed build `20261219-183948912-15`. IPA SHA-256 `982d85e4344edde2df7e587c1e7c659cb4f5f11412e2a65f067361bddd1a1511`. Verified four signatures, 36 resource seals, three distribution profiles, stamp `20261219-1838+db3d4d40` and matching arm64 symbols.
- Locked workspace tests: 1,077 passed on main and 1,070 passed on signed source, each with 20 ignored. A transient SSH close test failed on the first shipping run, then passed alone and in the full rerun. The separate laptop worker fix `79bef91f9` passed 83 targeted tests. The mobile client read back the expected thumbnail, and GPUI rendered the actual worker payload at 320, 390 and 430 points. No physical iPhone test.
- Independently matched the signed source archive, reran the 1,070 tests and 10 simulator driver tests, and verified one Apple upload. Earlier candidate `1797705425` was not uploaded. The laptop relay is in Worker 255. Gateway `d4eac68d6` carries the provider fixes through `dcb67ba4e` on the previous production base. Verified all 24 capabilities and no boot replay after cooperative cutover.

## Build 1797676526, continuous numbered prompt bubbles, December 19, 2026 (UTC)

- **Internal only.** At 10:45:17 UTC Apple confirmed upload and build `03d1744a-7417-4ef0-a4a6-c95d993ff4e4` was `COMPLETE`, `VALID`, unexpired and `IN_BETA_TESTING` for iOS 1.0. One internal group, zero external groups. No external review or App Store submission.
- The managed watcher recorded one internal announcement. Discord message `1583797336864456728` matched the staged summary and internal-only label, with no join link.
- The pinned prompt stays compact until the original scrolls into view. Its bottom edge then follows the original bubble while the number and text stay aligned. Prompt and queue numbers sit inside the bubble. Photo controls stay tappable until the thumbnails scroll away and the caption docks.
- Signed Mobile `d10e174b306108c6f269d26422806f05238a016e` includes the production patch from `e6b8218` via `b852665` on `928c470` (build `1797671787`, receipt `5576d8b`). Jcode `272b0b4bbad0f9765919979440532b9c90a93eb4`. Managed build `20261219-103614725-16`. IPA SHA-256 `8ff7ddf3a322e0e1f2462fb8414beda37a66665318e4e967209d9e7fd498c930`. Verified four signatures, 37 resource seals, three distribution profiles, source stamp `20261219-1034+d10e174b` and matching arm64 symbols.
- Locked workspace suites: 1,038 passed on main and 1,031 on the signed source, each with zero failures and 20 ignored. Native Linux GPUI scroll captures showed zero differing pixels in the fixed text and number regions at contact and on reversal for standard text, enlarged text, a long paste, a photo gallery, an image-only prompt and a wrapped gallery. No physical iPhone test.

## Build 1797671550, lower ink animation CPU, December 19, 2026 (UTC)

- **Internal only.** Upload `COMPLETE`. At 09:19:57 UTC Apple confirmed `a3e80633-be20-43ad-8a4b-d272b71dd4e9` was `VALID`, unexpired and `IN_BETA_TESTING`, with one internal group and zero external groups. No external review or App Store submission. The managed receipt and Discord message `1583775950909472889` matched the staged summary and internal-only label, with no join link.
- The sign-in logo and busy indicators repaint their own views, pause when inactive and respect Reduce Motion. Elapsed time still updates once a second at the visible end of a busy chat. Idle logo rotation reuses alpha masks at 20 Hz. Direct dragging and flinging do not use the idle frame cache.
- Signed Mobile `343cfe4d0705a5195e762943e5f826b3271a692b` preserves tab focus from `2b4aab3` and adds `c3a9ebc` with Jcode `4ca644b5d42a63a1d6bd422cef65d35d8c6da71b`. Main changes: `3926073`, `dc2ba8f`, `6a67ae2` and `b360ead`. The earlier CPU-only candidate was not uploaded. Managed build `20261219-091454897-15`. IPA SHA-256 `be766535a53e2345eae8484fd9ced3a35c7a864dfd29875f59a218ab2f4a35dc`. Verified four executable signatures, 37 resource seals, three profiles, `20261219-0911+343cfe4d` and matching arm64 symbols.
- Locked workspace suites: 1,016 passed on the signed source and 1,034 on `b360ead`, each with 0 failures and 20 ignored. Renderer checks covered 48 pixel-identical raster frames, drag orientation, suspension, reactivation and reduced motion.
- **Linux measurements, not iPhone results.** Eight matched headless UI tests used 60.417 → 3.455 CPU-seconds. In a separate warmed Xvfb busy-chat preview, main-thread CPU fell from 4.36% to 1.91% of one core and whole-process CPU from 106.18% to 93.09%. The unfocused sign-in preview used 0.4% of one core. No physical-device battery or CPU measurement.

## Build 1797671239, compact tab focus, December 19, 2026 (UTC)

- **Internal only.** Upload `COMPLETE`. At 09:16:18 UTC Apple reported build `bb16ffc5-d5b4-414e-b7bb-4f3626fd1167` as `VALID`, unexpired and `IN_BETA_TESTING` with one internal group and zero external groups. No external review or App Store submission.
- The managed watcher's receipt and Discord message `1583775946845065288` matched the staged summary, internal tester label and build number. No invitation link.
- Tabs keep their positions and touch targets. A taller mark and a moving underline identify the current session without opening a title pill. Busy sessions retain their activity color. Session names remain in the drawer and accessibility labels.
- Signed Mobile `2b4aab3b05561f5147b7a20a4034a626685ea8d4` on `827ec36` with Jcode `4ca644b5d42a63a1d6bd422cef65d35d8c6da71b`. Main change `adf254e`. Managed build `20261219-090830531-15`. IPA SHA-256 `f2d2ef256c42e27654f335e3f32700899372a73f94730868bf6198e2262e7be4`. Verified four executable signatures, 37 resource seals, three distribution profiles, `20261219-0905+2b4aab3b` and matching arm64 symbols.
- Locked workspace tests: 1,009 passed on the signed source and 1,035 on main, each with 0 failed and 20 ignored. Native Linux GPUI previews at 320, 390 and 430 points covered light and dark appearances, large type and reduced motion. With 32 tabs, a tap changed only the two affected marks and their underlines. Reversing a swipe restored identical pixels and committing switched from session 14 to 15. No physical iPhone test.

## Build 1797669361, ink lines, Send and version row, December 19, 2026 (UTC)

- **Internal only.** Upload `COMPLETE`. At 08:42:11 UTC Apple confirmed `VALID`, unexpired and `IN_BETA_TESTING` for `92c14ed9-6635-4b46-a515-794d65c5b72e`. One internal group, zero external groups. No external review or App Store submission.
- Regular session tabs already used the composer pen. Compact tab marks, session-map frames, drawer edges, menus, transcript frames and dividers now use that pen too. The Send arrow dims instead of becoming an ellipsis while unavailable. The empty chat shows `Jcode version (0.1.0), dev (#1797669361)` on one line, with the source stamp kept in diagnostics.
- Signed Mobile `827ec3692d4d96e39f9cc2885f807c7f5ae995b4` on `19b8743` with Jcode `4ca644b5d42a63a1d6bd422cef65d35d8c6da71b`. Main changes: `44ecc09`, `63804af`, `bb6dd08` and `208b50a`. Managed iOS build `20261219-083602094-15`. IPA SHA-256 `427bc72eb00404f8e3f51c78cfdf20206906df8504e0da36e8e50eb47c2d11ce`. Verified four executable signatures, 37 resource seals, three distribution profiles, `20261219-0826+827ec369` and matching arm64 symbols.
- Locked workspace tests on the signed source: 1,008 passed, 0 failed, 20 ignored. Native Linux GPUI previews checked compact tabs at 320 points, an offline draft at 390, the session map and the 940-point sidebar with enlarged text. No physical iPhone test.

## Build 1797667792, workspace tabs, transcript glass and composer usage, December 19, 2026 (UTC)

- **Internal only.** Upload `COMPLETE`. At 08:18:05 UTC Apple confirmed `VALID`, unexpired and `IN_BETA_TESTING` for `73a1f099-1f78-4b62-af04-e6d5a51bcfc8`. One internal group, zero external groups. No external review or App Store submission.
- All tabs share one row, grouped in map order. Horizontal swipes and held scrubs stay in the selected computer workspace or phone strip. A slight finger movement during a hold no longer switches tabs before showing options.
- The actual transcript fades under pinned todos, prompts, the Latest pill and the composer. The previous prompt stays pinned until the next prompt reaches it. Delivered numbers and independent Q1, Q2 positions use the existing gutter, including computer and voice queues.
- The compact footer uses reported prompt usage and fresh limits for the serving account without new requests. Computer sessions report limits but no context count. Missing data or a tight keyboard viewport leaves the editor space intact.
- Signed Mobile `19b8743c8cc3564c2f163dfeb79edfcec8b3ed46` on `0ec2e53` with Jcode `4ca644b5d42a63a1d6bd422cef65d35d8c6da71b`. Main implementation `3911a3f` integrated at `84720cd`. IPA SHA-256 `46a8f0d640c315558e05039f000d460b0b415dee3d386a45a167c5bb1ee6bc3d`. Verified four signatures, 36 resource seals, three distribution profiles, `20261219-0808+19b8743c` and matching arm64 symbols.
- Locked workspace suites: 1,003 passed on the signed source and 1,021 on `3911a3f`, with zero failures and 20 ignored each. Native Linux GPUI fixtures at 320, 390 and 430 points checked large type, both appearances, Reduce Transparency, prompt 99 pinned above 100 and two queued cards. With 15 interleaved tabs, a held swipe and return went 7 → 11 → 7 with the correct per-tab context values. No physical iPhone or live provider test.

## Build 1797656405, verified prompt numbers, December 19, 2026 (UTC)

- **Internal only.** Upload `COMPLETE`. At 05:08:16 UTC Apple confirmed `VALID`, unexpired and `IN_BETA_TESTING` for `56f24553-94e1-4355-a2e8-cadb3a241dc7`. One internal group, zero external groups. No external review or App Store submission.
- Inline prompts, pins and swipe previews show the same global number when known. Attached Cloud history uses the daemon’s hidden-prompt count. A short unattached preview does not prove the start of a chat. When the number is unknown, tap the text or photo caption to return to the original without a badge or arrow.
- A clipped computer history can use a verified overlap or an optional `prompt_count` on the existing newest-page response. No extra reads for numbering. The desktop and Worker experiments were not deployed, so a partial history can remain unnumbered until earlier pages establish its position.
- Signed Mobile `efb2d258077403808a71d40b4c23572fb6a70968` on `7b07750` with Jcode `4ca644b5d42a63a1d6bd422cef65d35d8c6da71b`. Main changes `b7e19f2` and `bf15799`. IPA SHA-256 `54dcee41361099eccd480438b85fab3fbb0a29da0c20e4e963b514d32a732d3a`. Verified four signatures, 36 resource seals, three distribution profiles, `20261219-0452+efb2d258` and the matching arm64 symbol UUID.
- Serial app and core suites: 980 passed on the signed source and 997 on clean main, each with 0 failed and 20 ignored. Linux GPUI loopback previews at 390 and 320 points checked #100, an unnumbered photo, taps back to both originals, and swipes in both directions with a pause before lift. The narrow preview used 1.4× text with Reduce Motion. A delayed older page added badges without moving the reading lines. No physical iPhone test.

## Build 1797650593, Latest pill and pinned todo swipes, December 19, 2026 (UTC)

- **Internal only.** Upload `COMPLETE`. At 03:28:34 UTC Apple confirmed `VALID`, unexpired and `IN_BETA_TESTING` for `7309acde-019a-4429-bcf0-a3cbeea54a9a`. One internal group, zero external groups. No external review or App Store submission.
- The lower, frosted Latest pill shows time since a known finish only while idle. Live activity takes priority. Pinned todo cards keep their own expansion, scroll position and text layout when swiping between tabs.
- Signed Mobile `7b07750816d38dc12beb884ae59aab94fb1481ec` on `aba02b3` with Jcode `4ca644b5d42a63a1d6bd422cef65d35d8c6da71b`. Main changes `39cf94b`, `f01bb1b`, `2da09cf`. IPA SHA-256 `e0b3a4a21166ae836ec040e2a08c65f4f40168f9a90a917c9066831e4933269a`. Checked four signatures, 36 resource seals, three profiles, `20261219-0322+7b077508` and matching symbol UUID.
- Hosted app and core suites: 967 passed on the signed source and 984 on the main source, each with 0 failed and 20 ignored. Native Linux previews at 320 and 390 points checked swipe reversal and return, including 1.6× text. The captured card pixels matched after settling. No physical iPhone test.

## Build 1797649800, reading and swiping through chat, December 19, 2026 (UTC)

- **Internal only.** Upload `COMPLETE`. At 03:17:29 UTC Apple confirmed `VALID`, unexpired and `IN_BETA_TESTING` for `cedd114e-5acb-4a42-81bc-7e098e81816c`. One internal group, zero external groups. No external review or App Store submission.
- The transcript scrolls behind a frosted prompt and composer. Pinned text wraps beneath its number. Earlier pages load before the top edge. A sideways drag shows the neighboring transcript and its activity clock before lift. Pausing mid-swipe no longer cancels a completed drag.
- Signed Mobile `aba02b3e96b07bec7105066a5f074f1899e27ba2` on `a231689` with Jcode `4ca644b5d42a63a1d6bd422cef65d35d8c6da71b`. IPA SHA-256 `027c883e71197f4e76f5422e607355bd0b231d29d4b289a0777113cc06e8acbe`. Verified four signatures, 36 sealed resources, three profiles and `20261219-0309+aba02b3e`.
- Signed source: 960 tests passed, 0 failed, 20 ignored. Clean main `b8b7e9f`: 72 focused checks passed. Native Linux previews checked both swipe directions, a held lift, light and dark appearances, and 320-point large text with Reduce Motion. No physical iPhone test.
- A delayed loopback prepend preserved the reading text pixel for pixel. The pin and inline badge agree, but a partial synced history has no global prompt count. Their numbers can increase as earlier user turns become known. No backend change was deployed.

## Build 1797644232, spatial agent notifications, December 19, 2026 (UTC)

- **Internal only.** Upload `COMPLETE`. At 01:45:11 UTC Apple returned `VALID`, unexpired and `IN_BETA_TESTING` for `850341ac-9316-46f5-b442-481f2f4ad6f8`. One internal group, zero external groups. No external review or App Store submission.
- One account-wide Live Activity with linked rows, a single-session layout, task progress, elapsed time and explicit overflow. Compact, minimal and expanded Islands identify the priority session by its live niri position or session name/initials. Window placement is never a routing key. Includes local alert summaries and native action symbols.
- Signed Mobile `a231689a2b655297cf7a0ab6c486b2fc7ec27872` integrates the iOS changes from `af99d3c`, `1f6f562`, `3a67184` and `d11b320` on `568ea710` with Jcode `4ca644b5d42a63a1d6bd422cef65d35d8c6da71b`. IPA SHA-256 `614f2524f0e007f8afb32ff8f2fa73429eeff01922daa170d35898a00868afd0`. Checked ZIP, sealed resources, four signed executables, three profiles and `20261219-0136+a231689a`.
- Hosted suites: 944 passed on the signed source and 950 on the committed main source (`c559bf9`), each with 0 final failures and 20 ignored. The latter retried a timing-sensitive swipe test. Worker/Swift fixture parity passed. Compiled 29 native preview contexts for device and Simulator. Desktop captures checked eight activity states, large text, both appearances, alert actions and draft handling. No physical iPhone or live push test.
- **Backend not deployed.** Remote spatial labels and new remote summaries require Worker changes `4e6b998` and `3535aeb`. Reconcile against the actual deployed artifact before rollout. A clean rebuild of the recorded Worker 253 source does not reproduce that artifact.

## Build 1797599528, free session map dragging, December 18, 2026 (UTC)

- **Internal only.** At 13:17:55 UTC Apple confirmed `COMPLETE`, `VALID`, unexpired and `IN_BETA_TESTING` for `e98a1c21-da2f-4a6c-8230-cc6fba5415f0`. One internal group, zero external groups. No external review or App Store submission.
- Drag with one finger in any direction, including diagonally, at any zoom or Fit. Starting on a card or **+** moves the map without opening or creating a tab. Lift to keep your place. The toolbar stays fixed, and the arrows bring the selected session back into view.
- Signed Mobile `568ea7108e450651b0eb2c146b6bc2630cffa062` applies main `71c74f33` to the prior release `66584d0` with Jcode `4ca644b5d42a63a1d6bd422cef65d35d8c6da71b`. IPA SHA-256 `8d967877fc9320e53d077196760a08fea786c8f7ca6036de50102acfa37125d3`. Verified four signatures, resource seals, three distribution profiles and `0.1.0-dev.20261218-1305+568ea710`.
- Hosted suites: 937 passed on main and 940 on the signed source, each with 0 failures, 20 ignored and 0 filtered. Tests covered a 37-session layout and switching from a drag to a pinch. Six native Linux preview runs checked motion at 40% and Fit, changes of direction, release position and tapping a moved card. No physical iPhone test.

## Build 1797596891, opening tab and laptop closes, December 18, 2026 (UTC)

- **Internal only.** At 12:34:58 UTC Apple confirmed `COMPLETE`, `VALID`, unexpired and `IN_BETA_TESTING` for `09a7baa7-e927-465b-8946-333542faf22b`. One internal group, zero external groups. No external review or App Store submission.
- **Settings → Opening tab** defaults to **Latest focus**. A newer Jcode focus on Niri wins when opening the app. Otherwise the last available phone tab wins. **Last on phone** opts out. Confirmed laptop closes remove eligible tabs without deleting history. Phone dismissals persist without terminating desktop work.
- Signed Mobile `66584d0dc6aae973cda33910e3f7b4a9495d5bc7` integrates main `db93735`, `53a2fe9` and `0ef6946` on the previous release `54d6f0b`, with Jcode `4ca644b5d42a63a1d6bd422cef65d35d8c6da71b`. IPA SHA-256 `26ba66b06d82b9a6342ee7e6123f6925f85789b7ae11463f21be687486da978d`. Verified four signatures, resource seals, three distribution profiles and `0.1.0-dev.20261218-1221+66584d0d`.
- Worker 253 (`40f9257`) and the laptop reporter (`8e6c6b3d0`) are live. All 31 live sessions matched Niri and reported focus times in the production readback. The reporter's isolated loopback and ephemeral D1 tests covered close detection and delivery without closing real windows.
- Hosted suites: 932 passed on main and 935 on the signed source, each with 0 failures, 20 ignored and 0 filtered. A 390-point native Linux preview verified 11 displayed selections with a synthetic account, including actual process restarts, the settings toggle, long-press dismissal, close fallback and refocus. No physical iPhone test.

## Build 1797595289, development version labels, December 18, 2026 (UTC)

- **Internal only.** At 12:14:30 UTC Apple confirmed `COMPLETE`, `VALID`, unexpired and `IN_BETA_TESTING` for build `0d313ae7-3397-4172-8aa5-8521505320cf`. One internal group and zero external groups. No external review or App Store submission.
- A blank chat shows `v0.1.0-dev.20261218-1200`, commit `54d6f0bf` and the installed build number. The UTC dev tag is independent of Apple's `1.0` marketing version. Crash and diagnostic metadata retain the source version separately from the build number.
- Signed Mobile `54d6f0bfe7e5fc3cee06efaf02f1aa57c2f27d46` applies `5e9595f` to the previous internal release `585ab0b` with Jcode `4ca644b5d42a63a1d6bd422cef65d35d8c6da71b`. IPA SHA-256 `73a5408919af7d50202dbd7830808924dd063f999b0c71266563d1f7af3d31d4`. Verified all four signatures, resource seals, three distribution profiles, matching versions and the embedded dev tag.
- Signed source: 921 tests passed, zero failed, 20 ignored. All 17 focused tests passed on both main and the internal source. Linux previews checked the label with and without bundle metadata at 320 and 390 points, including 1.6× text. No physical iPhone test.

## Build 1797529236, pinned prompts, plans and Git, December 17, 2026 (UTC)

- **Internal only.** At 18:33:37 UTC Apple reported upload `COMPLETE`, processing `VALID`, unexpired and `IN_BETA_TESTING` for build `44e50975-0984-4440-a110-be6d4013fad6`. One internal group, zero external groups. No external review or App Store submission.
- Signed Mobile `585ab0bad5116377e2d5dc912f7d875310be9e34` on the previous internal release line with Jcode `4ca644b5d42a63a1d6bd422cef65d35d8c6da71b`. IPA SHA-256 `dfdb34048716d9424c275a23eba07adf57e220df8b67a09918c19832ed0de561`. Four signatures, resource seals and three distribution profiles verified. The internal release includes computer delivery and navigation features not yet on public main.
- Scroll past a sent prompt and tap its pin to load the original, even across a history page. Queued text and voice have their own status until they appear in chat. Swarm reports and system notices do not replace your prompt. The plan starts with the intent and keeps whole-plan counts even when only active tasks are shown.
- The repository and Git status sit above the editor. Git opens to recent commits. Blue dots identify commits created in the session, independently of unpushed changes. In a computer-synced chat, the long-press menu disables fork, new in repo and new in home because those actions currently target Cloud. The top-right **+** opens a separate Cloud tab.
- Signed app and core: 919 passed, 0 failed, 20 ignored. Native Linux previews at 320, 390 and 430 points verified prompt navigation, independent Git counts and a 5,027-task plan. Nine synthetic sends covered both receipt and transcript arrival orders without missing or duplicate text. Physical iPhone, microphone and VoiceOver checks remain manual.

## Build 1797525102, adjustable session map zoom, December 17, 2026 (UTC)

- **Internal only.** At 16:40:52 UTC Apple confirmed upload `COMPLETE`, processing `VALID`, unexpired and internal `IN_BETA_TESTING` for `97e9f77f-7a44-4395-96c1-54265e79bee4`. One internal group, zero external groups. External `READY_FOR_BETA_SUBMISSION`. No external review or App Store submission.
- Pinch in chat to choose a window size. Lift to keep it, pinch again to see more, or spread to zoom back in. **Show map** still fits everything. Arrows bring offscreen sessions into view without switching chats.
- Signed Mobile `4ea09890d170dfc49a7b392333880095801db5db` applies `f58b003` to the previous internal release `fdc3db2`. Jcode `94d88d11b5ad908635c0f90fa950795b76e16a7b`. IPA SHA-256 `5af9811122a2cb94671d478b49aea34ce0f92793a28e832da03e42ad569f9d0f`. Four signatures, resource seals and three distribution profiles verified. Private receipts: `~/.appstoreconnect/builds/1797525102/`.
- Signed source: 901 passed, 0 failed, 20 ignored. Main: 33 focused checks passed. Its wider suite had 896 passes and one keyboard-layout failure in `cloud_line_keeps_git_and_picker_controls_distinct_at_large_text`, reproduced on the unmodified main baseline `e9b8097`.
- Raw GPUI touch tests cover repeated pinches, cancellation, reversal, Reduce Motion and draft ownership. In native Linux previews, 74% and 42% finger spacing produced stable 289 and 164 px windows at 390 pt (previously both 73 px), and 278 and 158 px at 375 pt. A 320 pt preview checked 88% and 31%. Preview gestures were injected, not tested on a physical iPhone.

## Build 1797522666, compact chat and live Git, December 17, 2026 (UTC)

- **Internal only.** At 16:03:15 UTC Apple confirmed upload `COMPLETE`, processing `VALID`, unexpired and internal `IN_BETA_TESTING` for `3f3e7d62-9a3e-4f99-91f6-6623ebb9db08`. One internal group, zero external groups. No external review or App Store submission.
- Signed mobile `fdc3db26f25464c87d14f8693e84346bf646baaf` applies `9e3aaa7` and `409f693` to `0f469c8`, preserving pinned prompts, delivery status and directory-scoped Git roots. Jcode dependency `94d88d11b5ad908635c0f90fa950795b76e16a7b`. IPA SHA-256 `bddbdf678224a81d882b3da651e5eb3c31afe9072866707f1b2008c366c89a51`. Four signatures, sealed resources and three distribution profiles verified. Private receipts: `~/.appstoreconnect/builds/1797522666/`.
- Git sits above a 44 pt default editor. The Working pill has a 26 pt face and 44 pt tap target. Command rows stay on one line and do not expand. Right-aligned output token estimates are green below 4k, amber from 4k and red from 12k. System notices retain disclosure.
- App and core: 897 passed on the signed source, 893 on clean main and 895 in the combined checkout. Each run had zero failures and 20 ignored. Native Linux previews covered 320, 390 and 430 pt widths, both appearances, 1.6× text, the simulated keyboard and scrolling. No physical iPhone test.
- Desktop `f1e03eb32` and Worker 250 (`1287a30`, guarded bundle `0cbd714`, SHA-256 prefix `e4cd673e4a77`) are live. The Worker retained its runtime, settings and 48 bindings. A local repository, isolated daemon, exact Worker and D1 produced the expected branch, short HEAD and counts on the native phone preview. Tapping the command or estimate left the pixels unchanged. Production health and authenticated list/metadata checks passed with Git reported by 16 live sessions.

## Build 1797521497, pinned chat prompts, December 17, 2026 (UTC)

- **Internal only.** At 15:57:20 UTC Apple confirmed upload `COMPLETE`, processing `VALID` and internal `IN_BETA_TESTING` in one internal group and zero external groups. No external review or App Store submission.
- When a sent prompt scrolls out of view, a numbered preview stays at the top of the conversation. Tap it to return to the original message. Queued prompts and automatic notices do not replace the preview.
- Feature `4c5ca55`, signed on the previous internal release as `0f469c8ce7e9d5eb63e07c3a51973ccb78bce374` with Jcode `94d88d11b5ad908635c0f90fa950795b76e16a7b`. IPA SHA-256 `5d174f369de5b25d2917122feabc19aaff37cab68040fb4fc15fc246c9544975`. Verified all four signatures, resource seals and three profiles.
- App and core suites: 772 passed on the published feature and 895 on the signed source, zero failures. Native Linux phone previews verified tap-to-return in light and dark themes at 390 points and at 320 points with 1.6× text. No physical iPhone test.

## Build 1797504290, pinch directly to fitted live windows, December 17, 2026 (UTC)

- **Internal only.** At 11:03:52 UTC Apple confirmed upload `COMPLETE`, processing `VALID`, unexpired and internal `IN_BETA_TESTING` for `e6c798a2-7ba4-4a68-876e-2c0c97bd460f`. One internal group, zero external groups, external `READY_FOR_BETA_SUBMISSION`. No public review or App Store submission.
- Signed mobile `9fa2a9f4eb7db093e5cfbef884f9db529881e8b8` integrates `b72ecc1`, `d56e965`, `5b1c293` and `d187964` with the previous internal release. Jcode `94d88d11b5ad908635c0f90fa950795b76e16a7b`. IPA SHA-256 `1ffc808291a487c3b792cc48c850ac94a560a54379f4d1d779e6f60ae3226cb3`. Verified four signatures, sealed resources and three distribution profiles. Private receipts: `~/.appstoreconnect/builds/1797504290/`.
- Frozen app and core: 889 passed, 0 failed, 21 ignored. Committed main: 37 focused tests passed. GPUI tests covered raw pinches, reversal, cancellation, read-only history ownership and a growing parked transcript matching the focused editor. Native Linux previews at 390 and 320 points loaded six loopback chats. Moving the selection kept all six window interiors pixel-identical. Physical iPhone gesture feel and frame pacing remain device checks.

## Build 1797502388, shared pinned todo card, December 17, 2026 (UTC)

- **Internal only.** At 10:28:21 UTC Apple confirmed upload `COMPLETE`, processing `VALID`, unexpired and internal `IN_BETA_TESTING` for `4b7f29fb-563a-4a16-9698-a62da24555fd`. One internal group, zero external groups, external `READY_FOR_BETA_SUBMISSION`. No external review or App Store submission.
- Signed Mobile `dea799959a438a670b81f8f4f96400b5302db695` carries the synced intent and shared view changes from `b9f7073` and `f2f2c75` onto the previous internal release. Jcode `94d88d11b5ad908635c0f90fa950795b76e16a7b` provides the GPUI component used by both clients. IPA SHA-256 `ed64daa88a5aa81fd4014cae9fd9e1bd75952c63a6eae044d1446af2f3c0f528`. Verified four signatures, resource seals and three distribution profiles. Private receipts: `~/.appstoreconnect/builds/1797502388/`.
- The compact card shows the agent’s understanding of the request above its progress. Expanding reveals phases, lanes and blockers. Completed reports remain in the transcript.
- Frozen release app/core tests: 881 passed, 0 failed, 21 ignored. Four shared view tests passed against each host’s GPUI revision. Native Linux phone previews covered expand and collapse at 390 pt in light and dark and at 320 pt in light with 1.6× text. No physical iPhone test.

## Build 1797500910, compact composer status, December 17, 2026 (UTC)

- **Internal only.** At 10:07:19 UTC Apple confirmed upload `COMPLETE`, processing `VALID`, unexpired and internal `IN_BETA_TESTING` for `ec5cc4e6-260b-4842-ac14-52c1a162c726`. One internal group, zero external groups, external `READY_FOR_BETA_SUBMISSION`. No external review or App Store submission.
- Signed mobile `572861ba486873abde5ad216a92c47a19eaa905e` applies main's `2e03cbc` layout change to the previous internal release. Jcode `75d908a395163ac5bf4ac50d1fc88eb37b79c7ba`. IPA SHA-256 `1cb027ff5e4e20a7e816469bf1cb1e6c0db19fd6e7983ab5858587ddacfbbe0a`. Verified four signatures, resource seals and three distribution profiles. Private receipts: `~/.appstoreconnect/builds/1797500910/`.
- The line below the editor uses 26 instead of 34 points at default text size. Short paths no longer create wide gaps, and repository names use the theme's secondary gray here and in the session list. The trailing repository keeps its wide tap target while typing.
- Release app/core tests: 875 passed, 0 failed, 21 ignored. Main: 871 passed, 0 failed, 21 ignored. Native Linux previews covered light and dark, 320 to 430 pt, typing, Git status and text scaling up to 3.1×. No physical iPhone test.

## Build 1797497513, synced history and one-line composer, December 17, 2026 (UTC)

- **Internal only.** At 09:08:22 UTC, Apple reported upload `COMPLETE`, processing `VALID`, unexpired and internal `IN_BETA_TESTING` for build `61e66122-5da6-46af-84fe-f6bfb87ca8ad`. Verified one internal group, zero external groups and external `READY_FOR_BETA_SUBMISSION`. No external review or App Store submission.
- Signed mobile source `2f7ce3efcde51a39eda29062a78ae8dfe0ae3c11` integrates the fix with build 1797497144's notification, ordered outbox and voice draft safeguards. Jcode dependency `75d908a395163ac5bf4ac50d1fc88eb37b79c7ba`. IPA SHA-256 `3ac33ac4d647865a3eae063e0fd99f03fb49d53e1c25d8dffed555b5408a42e9`. Verified four signatures, resource seals and three distribution profiles. Private receipts: `~/.appstoreconnect/builds/1797497513/`.
- A successful history read no longer marks the computer offline when the session is not accepting commands. The single line under the editor keeps **Sends to Cloud** visible while typing when that is the verified destination. Voice results on saved history stay in the draft.
- Hosted app and core suites: 873 passed, 0 failed, 21 ignored, 0 filtered. Loopback HTTP tests checked saved history, a 503 error, draft retention and live recovery. Native Linux previews covered light and dark themes, 320 to 430 pt widths, keyboard visibility, large text and Git status. No physical iPhone testing.

## Build 1797497144, session-first Apple notifications, December 17, 2026 (UTC)

- **Internal only.** At 08:53:24 UTC, Apple reported upload `COMPLETE`, processing `VALID`, unexpired and internal `IN_BETA_TESTING` for build `00313c9f-b37f-4f99-b178-34cc3ad38389`. Verified one internal group, zero external groups and external `READY_FOR_BETA_SUBMISSION`. No external review, App Store submission or announcement.
- Frozen mobile `cf3435acf2f8a5e8ae5beac323658bedbc0250ed` applies the iOS fallback from `45dd7e2` to the previous shipped build. Jcode source `75d908a395163ac5bf4ac50d1fc88eb37b79c7ba`. IPA SHA-256 `949440e8ef68dd43874c5491a689064f060f67e7e11bedb96fd60bbffc5511ee`. Checked ZIP CRC, four signatures, resource seals, three provisioning profiles, production push entitlement and `setSubtitle:`. Private receipts: `~/.appstoreconnect/builds/1797497144/`.
- Serial mobile tests: 650 app and 219 core passed, 0 failed, 21 ignored. Two shared formatter, 36 daemon push and 21 Worker tests passed. A private daemon and mock iOS client produced completion and input-needed alerts. The real Worker handler with intercepted APNs transport verified title, numeric progress and prompt subtitle, reply, routing and badges. No real device push or physical lock-screen check.
- The idle shared local daemon reloaded in place to `71da6c7cb`, which includes the formatter. The owner's managed dev host picked up `75d908a39` at its next normal start at 09:01:01 UTC. Verified the live executable digest and listening socket. No forced restarts or Worker changes. Existing independent sessions were left alone.

## Build 1797496645, workspace map and session interactions, December 17, 2026 (UTC)

- **Internal only.** At 08:43:52 UTC, Apple reported upload `COMPLETE`, processing `VALID`, unexpired, internal `IN_BETA_TESTING` and external `READY_FOR_BETA_SUBMISSION`. Build `6855536e-7025-4194-bfdf-85250747d158` was in one internal group and zero external groups. No external review, public beta, App Store submission or announcement.
- Frozen mobile source `304c6c48643d2c20fb8a47be07450d852db9adb1` integrates the session changes with the previous build's ordered outbox, voice draft and repository safeguards. Jcode dependency source `62c861260d407a10ca1fc25f0de90e4ac6d46584`. IPA SHA-256 `446f56df97a4b93dc7682dd8b00650ad251d37ff06e57ea2a1b1ceb174665a7a`. Verified remote and local hashes, ZIP CRC, four signatures, resource seals and three provisioning profiles. Private receipts: `~/.appstoreconnect/builds/1797496645/`.
- Hosted serial app/core run `20261217-003419738-3514652`: 649 app and 214 core tests passed, 0 failed, 21 ignored, 0 filtered. Includes blank history filtering, draft and image retention, single-line tab motion, both map entry menus, two-finger gestures, account limits and the interaction inventory.
- Native Linux preview `20261217-003419737-3514638`: a six-session fixture verified hold → **Show map** → workspace selection, inline **2×**, pixel-identical **Fit** and **Add to draft**. Checked 320-point light and 390-point dark drawers. A separate signed-in preview displayed live sessions and six real quota windows. Physical iPhone gestures and frame pacing remain device checks.

## Build 1797494786, completed plans and provider limits, December 17, 2026 (UTC)

- Apple upload `COMPLETE`, processing `VALID`, unexpired, internal `IN_BETA_TESTING`. Verified exact build `84d6d04d-0a43-4879-a9ed-339fa9291d2d` in one internal group and zero external groups at 08:16:22 UTC. External state `READY_FOR_BETA_SUBMISSION`. No external review request, App Store submission or announcement.
- Frozen mobile source `77e38c5e8f7283f5fc5644a0ec085e5c5c57a711` combines the session-context release with the fresh-session shortcuts, crowded tabs, completed todo summary and Accounts & limits. Voice source `f73ccaa8747dd14ccd678b96078da62e443a5604`. IPA SHA-256 `80b1572838f856b9c2ca3ceff96594ceb72c07b3e30233e53c349ffb4718136f`. All four code signatures and three profiles verified. Private receipts: `~/.appstoreconnect/builds/1797494786/`.
- App and core: 832 passed, 0 failed, 21 ignored. Native Linux preview confirmed a real archived conversation's four completion lanes and expanded details, plus live masked quota windows and login status in the drawer. Dark 390-point and light 320-point home checks used anonymized quota metadata on loopback. Not tested on a physical iPhone.
- Live computer quota producer `f73ccaa87`, backend `082e98a`, guarded bundle `9f5aa46`. Worker 249 (`98cdee10fe75`) verified active with unchanged settings, bindings and runtime. Health, authenticated live list and metadata readback passed. Provider limits are shown only when reported.

## Build 1797492733, fresh-session shortcuts and crowded tabs, December 17, 2026 (UTC)

- Apple upload `COMPLETE`, processing `VALID`, unexpired, internal `IN_BETA_TESTING` at 07:41:59 UTC. Build ID `e6d85487-deb1-472b-b566-b9662d31d37c`. External state `READY_FOR_BETA_SUBMISSION`. No external review request, App Store submission or announcement.
- Mobile source `4e8f868a2153469a463e78886b6d4046a51978a9`, voice source `f73ccaa8747dd14ccd678b96078da62e443a5604`. Signed IPA SHA-256 `7ec4209fa58b6a881f880f09e1c8c49b15ceb7f8a66fbcdb6da743567c23618c`. Build and verification receipts are in `~/.appstoreconnect/builds/1797492733/`.
- Holding a message or tab can open a fresh session in that Cloud workspace’s repository or home without copying the original history or draft. Synced computers cannot create blank sessions through this protocol. Compact strips retain a full neighbor and allow manual scrolling.
- Application and core: 818 passed, 21 ignored after correcting documentation-only inventory references. Native Linux preview with the loopback fixture verified all four shortcut destinations and 13 distinct creates. No physical iPhone testing.

## Build 1796813801, session gestures, tabs and images, December 9, 2026 (UTC)

- Apple confirmed external `IN_BETA_TESTING` at 11:06:32 UTC for build ID `c9091b40-815f-415b-a7d8-0ba89e1d17a4`. Exact build membership in Public Beta, enabled public link and release notes were verified. No production App Store submission or Discord announcement.
- Mobile source `c10e4d4d8c3a770156cd0e6b788bd6c78c3731ee`. Signed IPA SHA-256 `be3d34623a3c6f987ffb8db6975d0cc80898d11f721274a00e8aa8165e25305b`. Receipt: `~/.appstoreconnect/builds/1796813801/availability.json`.
- Fresh vertical gestures after session paging no longer inherit horizontal momentum. Crowded headers retain readable, tappable tabs in a scrollable strip. Draft, sent and generated images open fitted to the screen with pinch and button zoom. Hosted app/core tests: 750 passed, 20 ignored. The interaction inventory passed separately with the documentation-only ledger update `b55cdb0`. Physical iPhone gesture acceptance was not performed.

## Build 1796452647, transcript and composer polish, December 5, 2026 (UTC)

- **Public Beta available.** Signed build from frozen mobile source `7064f1ede0ed572167cdc3c536af8eff6acf648b`, pushed to main. Apple upload reached `COMPLETE`; exact Apple build ID `3c2180de-77cb-4a16-9c83-2c32803c7d73`. Exact-build release verification succeeded at `2026-12-05T06:44:07Z`, checking `VALID`, unexpired, external `IN_BETA_TESTING`, enabled Public Beta link and exact group membership. Release-specific notes read back from Apple. Availability-gated Discord notification posted as message `1578663189023957073`. The initial review API response was `WAITING_FOR_REVIEW`, not the final availability result. No production backend or daemon was activated or restarted.
- Fixes unclamped transcript culling during overscroll, adds a centered jump-to-latest activity/tool-description pill, and shows cached Git branch/worktree status beside the repository. Composer supports text/image paste and a Paste / Select All menu. Live voice now rotates relay sessions before their 60-second audio limit while retaining the five-minute recording path and ordered accumulated text.
- Masked serving-account identity is implemented end-to-end in upstream `31c67291f97505faeabae2012f57e82385aa0b18` and the pinned mobile SDK. The matching daemon and harness must be rolled out separately before the email appears. Older runtimes show `Account`. Cloud login email is never substituted and the raw-email telemetry gate is unchanged.
- Frozen-candidate acceptance passed **564 app tests, 0 failed, 16 ignored**, single-threaded to avoid known wall-clock gesture-test interference (receipt `20261205-063913223-120594`), plus all **174 mobile-core tests**. The 69 focused combined app checks also passed. Native paste bridge source exactly matches the successful arm64-apple-ios Swift cross-compilation. Final integrated interaction inventory passed 4 tests with 1 ignored. Physical iPhone menu, gesture and speech-recognition quality acceptance is not claimed.
- Signed IPA SHA-256 `ee7bed3f169f2b82410790326a67091bf6fdcc61550701bca0201ed733956dbf`. ZIP CRC, four bundle IDs/build numbers, three embedded profiles, camera/microphone permissions and native camera/clipboard bridge symbols verified. Existing Apple signing setup and target cache reused. Build-only lockfile resolution and exact source/build/verification receipts are archived privately under `~/.appstoreconnect/builds/1796452647/`. The original checkout's unrelated lockfile changes were preserved.

## Build 1794827452, composer alignment and shared transcript rendering, November 16, 2026

- **Public Beta available.** User explicitly requested a new TestFlight build after refining the composer buttons. Independent Apple verification at `2026-11-16T11:23:09Z` confirmed processing `VALID`, unexpired, internal/external `IN_BETA_TESTING`, automatic notifications enabled, public link enabled, and exact build membership in the paginated Public Beta relationship list. Apple build ID `9d083fc5-d466-4510-a1e7-e8e74bb545c5`. Release-specific test notes verified present.
- Frozen mobile source `8cb894c20f78baea37823c441a71acde4417eed0`, committed and pushed before building. Shared voice sibling `beaa566b86ff3e87d3f9ce8ff5eb36f64a04637e`, voice tree `7291fe4e2a920d1b766e32aa1fd2bd837c01224d`, matching the tested local voice contents. Managed-VM build used immutable Git source archives and the existing target cache, preserving the VM checkout's unrelated `Cargo.lock` change. No worktrees or daemon restarts.
- Composer plus/send now use centered matching SVG geometry, symmetric pill gutters and smaller painted circles while keeping 44-point touch targets. Synced results use ordinary tool cards rather than separate synced-output UI. Includes the prior transcript wrapping, list, code-scrolling, reader-position and reconnect/draft fixes. See `COMPOSER_ACTION_ALIGNMENT_2026_11_16.md` and `UNIFIED_SYNCED_TOOL_RENDERING_2026_11_16.md` for exact behavior and limitations.
- Hosted final check, complete workspace library tests and Clippy passed: **687 passed, 0 failed, 16 ignored**, test receipt `20261116-030759206-3501193`. Composer geometry also passed dark/light at 1.6x and 3.1x. Actual Linux native preview inspected at 390/dark/1x and 320/light/1.6x, including typed draft and enabled arrow. This is not physical-iPhone or Apple Simulator acceptance.
- Managed Apple cross-build through `justrust` and distribution signing completed at `2026-11-16T11:14:05Z`, cross-build receipt `20261116-111115385-16`. Actual IPA ZIP CRC, four bundle IDs/build numbers, three embedded profiles and camera/microphone permissions passed. The downloaded signed executable contains both new SVG assets and excludes the `Synced tool output` heading.
- IPA SHA-256 `500c898228e63f88968f5dc6f5732f47b8054f0bbe47f1b59c52f9054a532cda`. Unstripped binary SHA-256 `751c8bacdef5a08fe584c8cd713ab1b053678e7df9dc1bad1274aa81024362fc`. Downloaded hashes match the managed archive. Signed IPA, symbols, immutable-source provenance, build log, upload/API receipts and independent Apple verification are retained privately at `~/.appstoreconnect/builds/1794827452/` and the corresponding managed signing archive.
- Initial uploader stalled in an unacknowledged Apple TLS connection before any IPA part transfer. The blocked process was stopped; a bounded-timeout invocation persisted upload/file IDs for recovery. All three actual IPA parts transferred successfully, upload became `COMPLETE` at `2026-11-16T11:22:22Z`, and exact build processing was confirmed `VALID` before Public Beta association/submission. No App Store submission or production backend deployment was performed.

## Build 1794725000, recovered session fixes, November 15, 2026

- User requested a new release if the recovered sessions were all finished. Safe live cloud state checks at `2026-11-15T06:36:03Z` showed hedgehog, flamingo and scorpion idle with no pending interrupts; their final assistant messages explicitly confirmed task completion and passing focused tests. Unicorn had already completed and was not resumed. Raw read-only evidence: `~/.jcode/scratch/lifecycle/live-completion-check.jsonl` and `completion-summary.json`.
- Recovered commits: swipe snapping `39687486e0ccc0f2df58b84f6aa165928b4f633f`, progressive edge-overscroll plus/release-to-create `c13774ab0758a719f65ddc07abe93c07095be19c`, passage-menu coverage `c6e3b2db0c4dded0d617be56790b47f4b34355f1`. Missing behavior and tests were integrated on main as `22d2db1afd8cc26e93d71679c073a543370a7ad2`, preserving unrelated concurrent edits.
- Exact frozen mobile source `22d2db1afd8cc26e93d71679c073a543370a7ad2`; exact voice sibling `f63d8569a6c91c1684cd342a3bc90b6298050348`. Managed-VM signing and hosted acceptance both use immutable source archives and existing target caches. No worktrees, shared checkout resets or daemon restarts.
- Complete hosted exact-source acceptance passed: `justrust check --tests` record `20261114-224331739-202925`, core **139 passed / 3 ignored** record `20261114-224357696-204874`, app **473 passed / 11 ignored** record `20261114-224442934-210450`, all with zero failures. Independent integration-worker immutable app validation also passed all 473 tests. Both use the exact frozen production voice source, not a mutable sibling checkout.
- Managed-VM cross-build and distribution signing completed at `2026-11-15T06:45Z`. The helper initially looked for the IPA in the archive before copying it from the actual shared target; the existing signed IPA was recovered without rebuilding. Actual IPA CRC, four bundle build numbers, three profiles, camera permission, photo privacy and native bridge symbols passed. IPA SHA-256 `2286877cd077d492c35b4b224f830a4583f580e20936f248b1abd5e3460a79a4`; unstripped binary `11723c02c3cb81786939b48019e794c619c966b392d05f93f230418bc25e7d48`. Artifacts, source provenance, build and Apple receipts archived under `~/.appstoreconnect/builds/1794725000/` locally and on the managed VM.
- **Public Beta available.** Apple upload completed. Exact Apple build ID `301ba72d-a463-4f46-87c0-23104f9e6e1e`. Independent verification at `2026-11-15T06:49:35Z` confirmed `VALID`, unexpired, internal/external `IN_BETA_TESTING`, automatic notifications enabled, public link enabled and exact build membership in the paginated Public Beta relationship list. Release-specific notes are present. Physical iPhone gesture/VoiceOver acceptance is not claimed.

## Build 1794723251, image rendering and synced transcript parity, November 15, 2026

- **Public Beta available.** Exact Apple build ID `987d7664-4833-43cf-9426-018cfd1628dd`. Independent verification at `2026-11-15T06:30:07Z` confirmed `VALID`, unexpired, internal/external `IN_BETA_TESTING`, automatic notifications, public link enabled and exact membership in the paginated Public Beta build relationship. Image/photo-specific notes verified. Frozen production mobile source `a8234410f1e337c77eb0a243054ee8b95e124f17`, shared voice source `f63d8569a6c91c1684cd342a3bc90b6298050348`. Immutable managed-VM build, existing target cache, no worktrees.
- IPA SHA-256 `969107140619d59388a12437fa79cad064804688d8557dd69ac1832311802e49`, unstripped binary SHA-256 `e71b6ce9c778dd35eceb6f4d44645a1e103ce381612304ad4344f478b3276ab2`. Actual IPA CRC, four bundle build numbers, three profiles, camera permission and native media symbols verified. Receipts, provenance and logs: `~/.appstoreconnect/builds/1794723251/`.
- Assistant image-only responses, live/history image anchors and authenticated synced image previews now render inline. Synced structured tool calls/results use the cloud transcript cards, including errors, grouping and narrow layouts. Legacy prose fallback remains. Real PNG regression and four GPUI parity fixtures passed. No physical iPhone camera or pixel-identical cloud/synced acceptance is claimed.
- Hosted immutable acceptance: core 139 passed, 3 ignored. App 467 passed, 11 ignored, serial record `20261114-222108945-40062`. The app run used `ad35582a9c6f55057af0ace9f19530991c74d69f`, differing from the IPA source only by a test-only recorder-process race correction. Earlier app run had only that flaky test failure. Unique source archive paths avoided the independently verified shared hosted-mirror stale-source bug without local compilation.
- Backend additive image/tool columns and pinned combined worker deployed at `2026-11-15T06:19:32Z`: version `ba614d23-479a-4d43-9430-07ae4265d1cb`, deployment `1949aef9-e2b0-42c8-8215-66d246f3f6b0`. Candidate SHA-256 `977efa127e8e5b5ad50b03e2d78dd7c1ecaa62de5145827da7f4e9041bcf3b70`. Guarded rollout preserved 47 bindings, settings and unrelated modules. Backend suite 660 passed, 1 skipped; actual pinned-handler HTTP/SQLite tests passed.
- Desktop producer `f51a2aae9f5e9071467755ed46cec112dacf1491` activated by graceful session-preserving promotion/reload at `06:27:09Z`, daemon PID 5883 retained. Immutable runtime `mobile-parity-f51a2aae9-123b4c3b34bd`. Authenticated read-only production fetch of this existing session returned 892 messages, 2 images and 426 structured tool calls/results at `06:29:11Z`. No probe message was injected.
- Cloud disconnect incident: four sessions aborted together at `2026-11-14T22:58:36Z`, not normal task completion. Fix `7777c3e22` activated bridge-only at `2026-11-15T06:19:56Z`, without restarting the busy cloud daemon. Authorized original hedgehog/flamingo/scorpion sessions each received exactly one continuation. All three remained processing after the recovery clients disconnected. Completed unicorn was untouched. Existing long-lived old bridges pick up the fix on ordinary reconnect. Task completion is not claimed.
- Actual native GPUI phone-preview screenshot, not generated art and not Apple iOS Simulator: `~/.jcode/scratch/media-real-render/composer-before.png`. The media plus is inside the left edge of the bottom message composer. Screenshot SHA-256 `3a6b34ad6f1b0699649ce31b26797de303740b55d3121102c40141293780f048`.

## Build 1794697835, photo attachments, November 14, 2026

- **Public Beta available.** User explicitly requested TestFlight delivery and photo support in the current computer-synced session. Exact Apple build ID `4e05e71f-52e7-4e61-b47e-3e74bbb46abd`. Upload completed and processing is `VALID`. Independent verification at `2026-11-14T23:20:59Z` confirmed internal/external `IN_BETA_TESTING`, automatic notifications enabled, public link enabled, and exact build membership in the actual paginated Public Beta group relationship list. Photo-specific notes are present. Raw Apple receipts and upload/publication logs are archived with the build.
- Frozen mobile source: `bdef6cfd15250eab9f263234cde59771f3db2fb6`. Shared voice source: `1e62fbf0da21a018beab0d066e28b67499909360`. Built from an immutable `git archive` on the managed VM, mounting the existing target cache. No worktree, no duplicate target directory, and no changes to the VM checkout's unrelated live edits.
- Managed-VM build and distribution signing completed at `2026-11-14T23:12:54Z`. ZIP CRC clean, all four bundle IDs/build numbers correct, three embedded profiles present. Camera permission, photo privacy entry and both native media bridge symbols verified in the actual IPA.
- IPA SHA-256: `09336c11d5f93e6b4c8db3afc25023439e61207675a6849a3bb3ac901c1a55c3`. Unstripped binary SHA-256: `5cae4667bef26b03455af47014e8e09536dfc12fef5de862d8689d749f4ac4d3`. Artifacts, provenance, complete build log and verification receipt archived under `~/.appstoreconnect/builds/1794697835/` locally and the matching managed-VM build archive.
- Composer **+** offers camera and photo library, pending photo previews/removal and photo-only sends. Supports cloud and computer-synced chats. Camera JPEGs are bounded to 240 KiB each, with four attachments and 1 MiB decoded aggregate enforced before computer submission. Failed/uncertain computer delivery retains photos. Persistent synced transcript photo history and physical iPhone camera acceptance are not claimed.
- Backend deployed guarded image transport at `2026-11-14T23:02Z`, version `ea445aef-419a-433d-81e1-e0a97fbafb7f`, preserving all 47 bindings and settings. Old computers reject photo commands explicitly instead of silently dropping images. Backend acceptance: 650 tests, Rust mobile 98 tests, real HTTP/SQLite-to-Rust photo contract passed. Desktop runtime activation is tracked separately below.
- App hosted serial acceptance: 451 tests passed with 11 ignored; the inventory test read stale hosted checkout fixtures. Retrieved hosted-built test binary passed the exact inventory test against the frozen release archive using a read-only `bwrap` source mount. No local Rust compilation. Independent full native run likewise passed all 451 non-inventory tests, with only concurrent Android entrypoint ledger drift. Focused frozen-source photo tests passed 5/5 and attachment tests 7/7 after runtime reload. A fully read-only namespace trial blocked 12 temporary-file/microphone-fixture tests, not product failures. The corrected writable-runtime full frozen rerun was interrupted by the coordinated desktop reload, so no single combined frozen full-suite pass is claimed.

- Desktop safely activated at `2026-11-14T23:20Z` using snapshot-preserving promotion/reload, retaining all 45 preflight sessions including this one. Running shared-server/current immutable version `701dc57e5-dirty-7015563c3531`, `v0.99.1162-dev (701dc57e5)`, binary SHA-256 `b48cc1aa0570fadf99ce5d695872c2501cab2201200b4e7fd1b498a5c3fb4289`. Production D1 at `23:20:33Z` confirmed this session on `xps14` with fresh heartbeat and `live_images: 1`. No test message was injected into the user's session and no real photo/provider turn is claimed. Detailed protected receipts are referenced in backend `docs/MOBILE_PHOTOS_2026_11_14.md`.

## Build 1794694215, public November 14, 2026 (Pacific)

- **Public Beta available.** Source-freeze authorization received at `2026-11-14T22:06:58Z`. Separate explicit coordinator matrix-green authorization at `2026-11-14T22:26:45Z` approved upload and publication of this exact archived candidate and IPA hash.
- Exact frozen mobile source: `2142e7adc666cd31147132b7f5ca2e776e26bead` (`fix: preserve multiline editing in compact local chat layouts`), verified pushed before fast-forwarding the managed VM to that exact SHA. Shared voice source: `1e62fbf0da21a018beab0d066e28b67499909360` through `JCODE_SRC=/home/ec2-user/jcode`. Both tracked source trees were clean before and after building. Unrelated local source edits and VM Python bytecode were preserved.
- Managed-VM `scripts/cloud-ios-build.sh` completed at `2026-11-14T22:11:21Z`. Apple cross-build receipt `20261114-221028810-15` passed in 46.9 seconds. No workstation compilation or worktree. Coordinator acceptance tests remain separately owned and are not implied by this build.
- ZIP CRC clean. App, bridge, Live Activity and share extension have the four expected bundle IDs and build `1794694215`. Three embedded provisioning profiles are present. Distribution signing completed. `rcodesign verify` found no problems in all four executables, subject to its incomplete and potentially misleading verification warning, not proof of Apple acceptance.
- IPA SHA-256: `ea6ba66721908d4091e0d590ba8479d123faf2a0de2ab607db9e2b1bf90298d7`. Unstripped binary SHA-256: `ec673378baec8852a709d147f435d79a654165c248bb0ccde4423cebf1a73cd3`. Downloaded hashes match VM artifacts.
- Exact IPA, unstripped binary, complete build log and source provenance archived locally under `~/.appstoreconnect/builds/1794694215/` and on the VM under `~/.local/share/jcode-mobile-build/state/.appstoreconnect/builds/1794694215/`. Local archive also preserves compiler receipt, artifact checks and signature-verification log.
- Coordinator acceptance on immutable `2142e7a`: all eight full environment cells passed 442 tests each with 11 existing ignored; core passed 123 with three ignored. Extended seeds 50 through 57 passed 2,048 cases. Frozen hosted check, Clippy and build passed, together with native compact/landscape visual acceptance. Physical iPhone runtime acceptance and restart draft persistence are not claimed.
- Apple upload `COMPLETE` observed at `2026-11-14T22:30:19Z`. Exact Apple build/upload ID: `8eebf9a7-96ec-4bb7-bbb2-4a2df2e5a244`. Server reload interrupted client polling after all three upload parts were committed; the existing upload was recovered by ID and polled read-only, without duplicate upload. Exact build processing verified `VALID` before publication.
- Published exact build `1794694215` with en-US notes covering safer account switching and stale callbacks, pasted-code preservation, larger-text caret/layout, compact long-draft keyboard editing, and interrupted local delivery recovery when reopening tabs. No media feature or restart draft persistence claim. Submission initially returned `WAITING_FOR_REVIEW`.
- Independent Apple verification at `2026-11-14T22:30:41Z` (14:30 Pacific): processing `VALID`, not expired, external and internal `IN_BETA_TESTING`, `autoNotifyEnabled=true`, Public Beta group `publicLinkEnabled=true`, and exact build ID present in the group's actual paginated build relationship list. This records actual public-beta availability, not merely submission. Protected local archive preserves authorization, upload receipt/log, processing response, publication log, complete final Apple build/detail/group/membership/notes JSON, verification script and availability log.

## Build 1794631199, public November 13, 2026 (Pacific)

- **Public Beta available.** Coordinator explicitly authorized upload and public distribution at `2026-11-14T04:45:36Z` after the final matrix passed. Supersedes prepared build `1794629010`, which was not uploaded and must not be uploaded.
- Exact mobile source: `04058c1758d0207e8a6275a39c05ce5af609ad01`, pushed to `origin/main` and fast-forwarded on the managed VM. Shared voice source: `1e62fbf0da21a018beab0d066e28b67499909360` at `/home/ec2-user/jcode`, explicitly selected with `JCODE_SRC`. Both tracked source trees were clean before building. No app code was changed by release operations.
- `scripts/cloud-ios-build.sh` completed at `2026-11-14T04:40:53Z` (November 13, 20:40 Pacific), using the managed VM's Apple SDK/linker and existing signing setup. Cross-build receipt `20261114-044001660-16` passed in 46.3 seconds. No local workstation compilation. Test acceptance is separately owned by the coordinator.
- ZIP CRC clean. App, bridge, Live Activity and share extension all carry build `1794631199`. Distribution signing completed. `rcodesign verify` reported no executable signature problems across all four executables, subject to its incomplete-verification warning, not proof of Apple acceptance.
- IPA SHA-256: `3cbba297ca2d373437cc98d508f540732ab3801127ff2b288fe5f25cebc783d5`. Unstripped binary SHA-256: `563b54327d64d839b1bd16323a3069654776324b67e58b25db4d7ea8ca45bb48`. Downloaded artifact hashes match the VM artifacts.
- Exact IPA, unstripped binary, source provenance, build log, bundle/CRC/hash verification and executable signature verification are archived under `~/.appstoreconnect/builds/1794631199/` locally and `~/.local/share/jcode-mobile-build/state/.appstoreconnect/builds/1794631199/` on the VM. The local archive also preserves the compiler receipt.
- Final coordinator acceptance: four reduced-motion full matrix cells and four normal-motion full matrix cells each passed 426 tests with 11 ignored. Core passed 123 with three ignored. The 2,048-case stress run, nine focused interaction tests, 38 keyboard tests and four targeted motion modes were green. See the coordinator-owned simulator sweep record for scope and limitations. Physical iPhone runtime acceptance is not implied.
- Apple upload `COMPLETE` at `2026-11-14T04:47:42Z` (November 13, 20:47 Pacific). Apple build ID `a877dd9b-6ae2-4d03-a4bf-30dd74ab0e94`. Updated en-US test notes cover synced-chat rendering, local computer session settings, uncertain delivery status, landscape drawer spacing, and Reduce Motion keyboard/streaming/voice fixes. Added to Public Beta and submitted for beta review, initially `WAITING_FOR_REVIEW`.
- Final Apple verification at `2026-11-14T04:48:10Z` (November 13, 20:48 Pacific): processing `VALID`, external and internal `IN_BETA_TESTING`, automatic notifications enabled, and exact build present in the Public Beta group's build list. Authorization, upload/publication logs, processing response, final Apple build/group/notes receipt and availability log are preserved in the protected build archive. This records actual public-beta availability, not merely upload or submission.

## Build 1794629010, prepared November 13, 2026 (Pacific)

- **Prepared and signed only. Not uploaded or submitted.** Upload/public distribution remains gated on the coordinator's final acceptance authorization.
- Exact mobile source: `04f570517debba10a14af1b42949356d3445ecf3`, fetched from `origin/main` onto the managed VM with a fast-forward. Tracked source was clean. Unrelated VM Python bytecode was preserved.
- Shared voice source: `1e62fbf0da21a018beab0d066e28b67499909360`, clean tracked source at `/home/ec2-user/jcode`, explicitly selected with `JCODE_SRC` as in the prior verified release.
- `scripts/cloud-ios-build.sh` completed at `2026-11-14T04:04:57Z` (November 13, 20:04 Pacific). Apple cross-build receipt `20261114-040331960-16` passed in 80.2 seconds. This uses the managed VM's Apple SDK/linker, not local workstation compilation. Tests are tracked separately by the coordinator and are not implied by this build.
- ZIP CRC clean. App, bridge, Live Activity and share extension all carry build `1794629010`. Distribution signing completed, and `rcodesign verify` found no problems for all four Mach-O executables. The verifier warns that its checks are incomplete and potentially misleading, so this is not proof of Apple acceptance.
- IPA SHA-256: `08d8fe4df1bb4b315a0fd28985dad2980d06309dbe294710658f458a921e992a`. Unstripped binary SHA-256: `bd5468c6f17a4426282ccffc0d0c58ec6898e2c376e0f51189a77729d06c39b7`.
- Exact IPA, unstripped binary, source provenance, build log, bundle/CRC/hash verification and executable signature verification archived locally under `~/.appstoreconnect/builds/1794629010/` and on the VM under `~/.local/share/jcode-mobile-build/state/.appstoreconnect/builds/1794629010/`. Local downloaded IPA hash matches the VM artifact.

## Build 1794621085, submitted November 13, 2026 (Pacific)

- Version 1.0, source `6f91b68`, including live computer session chat, notification routing, richer Live Activity progress, and synced-session UI coverage. Source committed and pushed to `origin/main` before building.
- Built and distribution-signed on the managed VM with `scripts/cloud-ios-build.sh`, `JCODE_SRC=/home/ec2-user/jcode` (shared voice source `1e62fbf0d`). All four bundle build numbers verified as `1794621085`, ZIP CRC clean.
- Hosted compile check passed. Final hosted core library tests and all 19 filtered synced-session UI tests passed after fixing the expanded Live Activity capacity expectation and allowing the protocol error diagnostic. Hosted connectivity temporarily failed, then recovered. No local compilation was enabled on battery.
- IPA SHA-256: `8958f4bf501bdf719a6d1c0169677d73e0b7538f6e46c4b9a191e95af911c39c`. IPA and unstripped binary archived under `~/.appstoreconnect/builds/1794621085/`.
- Apple upload `COMPLETE`. Apple build ID `9d9b480b-0edb-4ae9-b226-a4df83988ca2`. Added to Public Beta with updated test notes, submission returned `WAITING_FOR_REVIEW` at approximately 18:03 Pacific (`2026-11-14T02:03:33Z`). This records submission, not approval.
- Follow-up at 18:04 Pacific confirmed external and internal `IN_BETA_TESTING`, with automatic notifications enabled. The build is available for external testing.
- Independent release verification at 18:06 Pacific (`2026-11-14T02:06Z`): Apple reported processing `VALID`, external and internal `IN_BETA_TESTING`, automatic notifications enabled, and build `1794621085` present in the Public Beta group's build list. The archived IPA SHA-256 matches the value above, its app and extension build numbers agree, and the archived Mach-O binary contains the live-local transport's `On your computer`, `Computer sync unavailable`, and `Message delivery uncertain` strings. Feature commits `b0781f6` and `d1d69ff` are ancestors of release source `6f91b68`; no duplicate upload was needed.
- Recovered hosted validation: workspace/test compilation passed (`20261113-180454274-1195229`), core mobile-sync tests passed 15 with one ignored benchmark (`20261113-180518339-1197228`), and all nine actual live-chat GPUI tests passed (`20261113-180545433-1200045`, filter `synced_sessions::chat::tests`). Validated HEAD `7efcaec` differs from release source `6f91b68` only in this release record, not application code. No local compilation was used.
- Compatible backend rollout completed at `2026-11-14T02:37Z`, version `77039949-c1ed-4d7e-bbcf-ad6b1f80200a`, preserving all 47 production bindings and non-annotation settings. Real production composer-API command `88598cde-2df1-4dba-a6e3-b9cde7595e8d` reached the same local desktop session, completed with `target=local`, and its exact reply appeared in both daemon history and synced transcript by `02:39:44Z`. No cloud transfer was used. Public Beta membership was reconfirmed at `02:28Z`; no additional app upload was needed for this server-only fix. Physical iPhone interaction is not claimed.

## Public beta: build 1794498559 submitted November 13, 2026 (Pacific)

- Public link: https://testflight.apple.com/join/ZHSYwcyf (group "Public Beta", no tester limit).
- Build 1794498559 added to the group with en-US "What to Test" notes and submitted for beta app review: `WAITING_FOR_REVIEW`. The previous public build was 1793952485 (Nov 6).
- Repeat for future builds with `python3 scripts/asc_public_beta.py BUILD_NUMBER --notes-file release-notes.md`. Notes are attached to that exact build's **What to Test** field. With the release machine's `DISCORD_RELEASE_WEBHOOK` configured, those same notes are announced after external availability is verified. See [release notes](RELEASE_NOTES.md) for pending-review handling and duplicate protection. Later builds of version 1.0 usually clear beta review quickly.
- App Store 1.0 (build 1793919915) has been `WAITING_FOR_REVIEW` since November 5.

## Build 1794616894, uploaded November 13, 2026 (Pacific)

- Source: `523382d` (clean tree). Changes since 1794600756:
  - Settings → "Sign cloud machine in to OpenAI" (`da6ffe1`). It runs OpenAI device-code login on the cloud machine, copies the code to the clipboard and opens the approval page.
  - A one-tap "Continue" action on finished-turn notifications (`db798e3`).
  - Live Activity rows with an origin chip ("Cloud", "XPS 14") and a live run timer (`523382d`).
- Shared `jcode-voice` from jcode `1e62fbf0d`, mounted via `JCODE_SRC=/home/ec2-user/jcode`. Built with `scripts/cloud-ios-build.sh` on the managed VM, reached over recovery SSH.
- The cloud runtime was updated to `v0.99.1097-dev (1e62fbf0d)`, which adds `jcode login --device-code`. A real start against OpenAI returned a code with the JSON keys the app parses.
- Tests: mobile workspace 503 passed and 1 failed. The failure was the coverage ledger, fixed in docs commit `0ed84b6` (only `docs/` changed). Worker 612 passed. jcode `agents_status` 6 passed.
- ZIP test clean. Signed IPA SHA-256: `b47e9cf48d642b4b91d36e4e23831313b21cbd3edff19f859a33378b51a39228`, archived under `~/.appstoreconnect/builds/1794616894/`. Upload state `COMPLETE`. Not submitted to the public group.
- Backend at upload time: production version `48106728-972a-455e-b8c0-cb95e88d6ea3`. The push payload carries `origin`, `repo` and `duration_secs`. Live items carry `origin` and `since`.

## Build 1794600756, uploaded November 13, 2026 (Pacific)

- Source: `3887354` (clean tree). App changes since 1794498559: Google sign-in sheet (`ab6cd58`), gestures (`8af0a54`), pull to reconnect (`bef3f24`).
- Shared `jcode-voice` from jcode `8ca50a9c9` (master), mounted via `JCODE_SRC=/home/ec2-user/jcode`. The default `/home/jeremy/jcode` checkout on the VM is stale (`c675d26f14`, no `connect_relay`) and fails the build.
- Built with `scripts/cloud-ios-build.sh` on the managed VM. The managed SSH proxy never reported the machine ready, so the VM was reached with the API's `recovery: true` connect and the pinned host keys.
- Tests: mobile workspace 484 passed (three of them only on a solo rerun). Backend 599 passed, 1 skipped.
- ZIP test clean, main app and both extension build numbers `1794600756`. Signed IPA SHA-256: `2c61b223c87cd06fec33bb107a3b8dd2355686102566cda47a41be0e1404a6e1`, archived under `~/.appstoreconnect/builds/1794600756/`. Upload state `COMPLETE`. Apple build ID `87f87cad-01aa-4f35-b29a-60eaf98b3ee4`, processing `VALID`, internal `READY_FOR_BETA_TESTING`, external `READY_FOR_BETA_SUBMISSION` (not submitted to the public group).
- Backend at upload time: production version `5332938c-9b04-4dcf-aaa9-c72a4a60db56`, source `c2a4217`, which shows the session name on the notification's second line (`docs/PUSH.md`). The notification layout is server-side and does not depend on this build.

## Build 1794498559, uploaded November 12, 2026 (Pacific)

- Source: `3030c2d`. Repeated pull-to-talk: one held finger can send several voice messages (`docs/VOICE_REPEAT.md`). Commit also carries another session's drawer-touch tests in `src/app/scroll_tests.rs`.
- Shared `jcode-voice` from release pin `3cccd6998228ce124c016fa671124e76e97b97ad` via `JCODE_SRC`.
- Tests: app suite 385 passed, 0 failed, 11 ignored. Core suite 89 passed. Backend 598 passed.
- All four bundle build numbers `1794498559`, ZIP test clean. Signed IPA SHA-256: `2d95ebd078d67916fe74211bf7862961258f3c2ae62fd43a933cd83fc1de533b`, archived under `~/.appstoreconnect/builds/1794498559/`. Upload state `COMPLETE`. Apple build ID `e2462b79-fd8f-460b-b9a3-4cb1f7b2bbfb`, processing `VALID`, internal `IN_BETA_TESTING`.
- Backend: raised voice start limits (12/min, 200/day), commit `5288d1c`, deployed 2026-11-13 as version `d843a2e0-42c9-42c3-9fa5-f4ff909cbc5d` using the local wrangler login. Verified live: 5 session starts inside one minute all returned 101 (the old limit rejected the 4th).

## Build 1794494539, uploaded November 12, 2026 (Pacific)

- Source: `809ac4a` (clean tree). Adds Settings → "New sessions start in", a configurable default directory for new sessions (`docs/DEFAULT_DIRECTORY.md`). Includes the outside-tap keyboard dismissal fix from 1794467643.
- Shared `jcode-voice` from release pin `3cccd6998228ce124c016fa671124e76e97b97ad` via `JCODE_SRC`, as for 1794467643.
- Tests: app suite 378 passed, 0 failed, 11 ignored (includes the coverage ledger). Core suite 89 passed.
- ZIP CRC passed, all four bundle build numbers `1794494539`. Signed IPA SHA-256: `3d2ae7ba8881535cff5d4b287fc71d98d5a74a9d5d9cc74551b3da044a2107ae`, archived under `~/.appstoreconnect/builds/1794494539/`. Upload state `COMPLETE`. Apple build ID `02ad8831-b40a-4a01-b462-ec904bfbe4e4`, processing `VALID`, internal `IN_BETA_TESTING`.
- Backend at upload time: production version `e22824e4` serves realtime voice and push. Voice verified end to end with a real account.

## Build 1794467643, uploaded November 11, 2026 (Pacific)

- Source: `13dbeeb` (clean tree). Pins GPUI `d2a9e0f8ae74a8b28899b0a2fc68ac4c761fd364`, which stops UIKit text-interaction recognizers from cancelling touches across the whole view. Tapping outside the composer now reaches the blur handler and dismisses the keyboard. See `docs/INPUT_FOCUS.md`.
- Shared `jcode-voice` built from release pin `3cccd6998228ce124c016fa671124e76e97b97ad`, mounted via `JCODE_SRC`, because the local `../jcode` checkout has diverged and lacks `connect_relay`.
- Built with `scripts/cloud-ios-build.sh` on the managed VM. ZIP CRC passed, all four bundle build numbers `1794467643`. Signed IPA SHA-256: `c2910ed5155f4b0b3342549825f9382bd9be0612274e45b7bd7d4f5398667a3b`, archived under `~/.appstoreconnect/builds/1794467643/`.
- Upload state `COMPLETE`. Apple build ID `6693c3ed-2128-437d-8fb9-afa30b3d5100`, processing `VALID`, internal `IN_BETA_TESTING`, auto-notify on.
- Known server issue, not fixed by this build: production `api.jcode.sh` returns 404 for `/v1/voice/realtime`, so the app shows "Cloud voice is not ready". The relay exists only on backend branch `feat/managed-cloud-hosts` and needs a Worker deploy.
- Headless tests do not exercise UIKit recognizers. Physical iPhone validation of outside-tap dismissal remains outstanding.

## Build 1794144761, uploaded November 8, 2026 (Pacific)

- Source: `f4706c316d0100806a3b371107668661b19ce903` (clean tree). Adds SSH zlib compression, always-on timing logs, floating git pull-tab card, connection/foreground revalidation fixes and RuntimeInfo open-latency reduction since 1794134170.
- Signed IPA SHA-256: `60ad44b677d64a8cf06f78a991dd041440f37c768be2aae6a0e0f6b100beeac1`. IPA and unstripped binary archived under `~/.appstoreconnect/builds/1794144761/`.
- Uploaded about 05:34 Pacific. Apple build ID `03bdf1b5-0d17-4ada-94ec-e8ff53f66684`, processing `VALID`, internal `IN_BETA_TESTING`. No new test run for this release.

## Build 1794134170, uploaded November 8, 2026 (Pacific)

- Fixes voice TLS trust on iOS. The previous native-root loader searched for Unix/OpenSSL certificate files absent on iPhone. Shared transport now explicitly uses bundled trusted roots, preserving certificate, hostname and expiry verification.
- Mobile source: `c3fb286ecfcec955071534659a37b6eb750fff29`. Shared source: `3cccd6998228ce124c016fa671124e76e97b97ad`, including implementation `a74b45569`. Both source fixes are committed. Account-only cloud relay remains unchanged, with no device provider key or direct-provider fallback.
- Built from a committed-source archive, sharing the existing Rust target directory. No branch or worktree was created. Unrelated unfinished Git UI edits and demo hooks were excluded and preserved untouched in the original checkout.
- Real production rootless probe reproduced the original `IoNotFound` and proved the fixed transport completes verified TLS and reaches expected HTTP 401 using a deliberately invalid bearer. No microphone audio, valid credential or billable transcription was used.
- Hosted voice integration: **95 passed**, receipt `20261108-023920669-1861761`. Hosted workspace: **453 passed, 14 ignored, 3 filtered out**, receipt `20261108-023835310-1856843`.
- Exclusions: existing `selection_is_read_only_copyable_and_done_releases_focus`, Git inventory `production_event_inventory_matches_reviewed_coverage_ledger`, and Git geometry `git_overlay_owns_metadata_header_and_controls`. The unfiltered workspace is not claimed green. A separate asynchronous snapshot fixture race was corrected without changing production capture behavior.
- Signed iOS build passed using the local Apple SDK/linker, exact-source prebuild receipt `20261108-023828886-1840477-pre`. ZIP CRC, microphone permission description and all four bundle build numbers passed.
- Signed IPA SHA-256: `18d9b3beeecf60437e65d1f9235fcc2d0779811d8ca4e5f4d8cae80b3116d765`. Unstripped binary SHA-256: `e9d7ab1452e93a2e2d34ff51f947f2f6e72113245a9043c83b677c07639faba4`. Exact artifacts, probe source, logs and provenance archived under `~/.appstoreconnect/builds/1794134170/`.
- Apple upload date: **02:41:15 Pacific** (`2026-11-08T10:41:15Z`). Upload `COMPLETE`, processing `VALID`, internal `IN_BETA_TESTING`, automatic notifications enabled, verified at **02:42 Pacific**. Apple build ID: `665cf853-1183-415d-8e8e-3e4fc0d0bf14`. External `READY_FOR_BETA_SUBMISSION` is not public-beta approval.
- Published en-US notes explain the secure-connection fix and request iPhone microphone/live-text/finish/cancel validation. Physical iPhone runtime acceptance remains outstanding.

## Existing release verified November 7, 2026 (Pacific)

- App Store Connect app: `6830033634` (`sh.jcode.mobile.rust`).
- Version: `1.0`, build: `1793974515`.
- Uploaded: November 6, 2026 at 06:16:05 Pacific (`2026-11-06T14:16:05Z`).
- Apple processing: `VALID`. Internal testing: `IN_BETA_TESTING`.
- Archived unstripped binary SHA-256: `42232275a8db75b51c828ced89a71153429a5ee7d055ddc1795bcdda9e06a023`.
- This matches the local iOS release binary built at 04:39 Pacific, after the last application-source change `f9388ec` at 04:18. Subsequent commits through `4fa442e` changed cloud build tooling and documentation, not application behavior.
- The Internal group has access to all builds. Public Beta distribution is separate and is not implied by internal availability.

## Build 1794115398, prepared November 7, 2026 (Pacific)

- Source: `30daa1972f17`, including thinking-scroll fix `daf60a5` and voice-gesture UI `30daa19`.
- Thinking/transcript following now anchors against freshly measured layout before paint instead of easing toward the previous frame's scroll limit. Conservative tail windowing keeps cached tail rows visible on the first jump/append frame.
- Voice overscroll now reveals a pull-sized bottom semicircle with a microphone, without reflowing the transcript.
- Signed IPA SHA-256: `b60cba35544b35abd00befd16d87f6fb87a422ecbc2b769a97888df9bd3ae472`.
- ZIP CRC passed. App, bridge, Live Activity and share extension all have build `1794115398`.
- Release iOS cross-build used `justrust` locally because the Apple SDK and linker are installed on this machine.
- Hosted check passed: `20261107-211731128-74143`.
- Final serialized app suite: **293 passed, 0 failed, 11 ignored**, receipt `20261107-212308726-116301`, source `30daa1972f17`, clean tree.
- Core suite: **60 passed, 0 failed, 2 ignored**, receipt `20261107-211746485-75184`.
- Larger-text (1.3x) scroll suite: **7 passed**, receipt `20261107-211936167-86164`.
- Test runs used automatic local fallback following a verified hosted DNS timeout. The hosted check receipt explicitly reports `remote on hosted`.
- Uploaded November 7, 2026 at **21:25:15 Pacific** (`2026-11-08T05:25:15Z`). Upload state `COMPLETE`.
- App Store Connect build ID: `d5508cb5-3d2d-433a-9283-9ecad730501b`. Verified `VALID`, internal `IN_BETA_TESTING`, automatic notifications enabled. External state remains `READY_FOR_BETA_SUBMISSION`, not public-beta approval.
- Added TestFlight notes describing both changes and requesting real-iPhone checks for thinking/tool/response transitions, scrolling, keyboard resize and voice overscroll.

## Build 1794117691, prepared November 7, 2026 (Pacific)

- Source: `28c1738ba8b480ec968f9200c875338c360e6f8c`. Includes chronological streaming phases, desktop-timed block reveal/fades, finite paint-only tail glide, steady thinking/activity placement, and manual-scroll handoff.
- Also includes the latest stable bare-mic voice smoothing (`2736c97`) and pinch session map (`d678ece`). No extra voice status cards or composer reflow.
- Full hosted workspace suite: **398 passed, 0 failed, 13 ignored**, receipt `20261107-220010809-163927`. Hosted check: `20261107-220009514-163849`.
- Genuine 1.3x text runs: streaming **7 passed**, scroll **7 passed**, local receipts `20261107-220125183-169276` and `20261107-220136750-170358`. Reduce Motion scroll **7 passed** and chronology **1 passed**, receipts `20261107-220233519-176391` and `20261107-220234478-176669`. Local execution is required for these environment overrides because the hosted allowlist does not forward them.
- Signed iOS build passed using the local Apple SDK/linker, receipt `20261107-220138724-170580`. ZIP CRC passed. App, bridge and both extensions have build `1794117691`.
- Signed IPA SHA-256: `22d1c2059474691f80fcdd6e986dc0b2fc802787da709b48fe4d443b085fe928`. Unstripped binary SHA-256: `85dcad269320c4845a2199a6c97f128f5b03c5fa05ec629fa67faa7072ec3e88`.
- Exact IPA, unstripped binary and provenance manifest archived under `~/.appstoreconnect/builds/1794117691/`.
- Uploaded November 7, 2026 at **22:03:28 Pacific** (`2026-11-08T06:03:28Z`), upload state `COMPLETE`. Apple build ID: `2a51d4fe-e6d6-4eb8-87eb-79620acf6ba9`.
- Verified Apple processing `VALID`, internal state `IN_BETA_TESTING`, automatic notifications enabled. External state `READY_FOR_BETA_SUBMISSION` is not public-beta approval.
- Updated existing en-US TestFlight notes with the fixes and explicit request for real-iPhone streaming/scroll/keyboard/large-text validation.

## Validation limits

The reported bouncing thinking/transcript rendering was observed by the user on physical iOS. No iPhone was connected to the release workstation during investigation. Linux GPUI layout tests can check transcript anchoring and reader-scroll behavior but cannot prove physical-device frame pacing or Metal presentation quality.

## Build 1794124180, uploaded November 7, 2026 (Pacific)

- Source: `5fa86ca` (same application code as 1794117691, docs-only delta).
- Signed IPA SHA-256: `e77b020c772756ea369cb9bceb1906095f403770a6857a9c77e95d6cc0702c6e`. IPA and unstripped binary archived under `~/.appstoreconnect/builds/1794124180/`.
- Uploaded at about 23:52 Pacific, upload state `COMPLETE`.

## Build 1794132459, uploaded November 8, 2026 (Pacific)

- Source: `19e636742c41a49fae6a82d14c93dd2ce713f52b`. Mobile dictation uses only the signed-in Jcode account and authenticated cloud relay. No Nari provider-key setting, local key loader or direct-provider fallback is used.
- Signed iOS build, distribution signing, ZIP CRC and all four bundle build numbers passed. Unrelated edits in `src/app/git_info.rs` and `src/app/modal_ownership_coverage.rs` were preserved, so this was not a clean-tree build. Archive-time working patch and provenance are saved with the release.
- IPA SHA-256: `ded061bf1f397cca08093da7acd4344e3f26e802d70d4696ace214804f538fc1`. Unstripped binary SHA-256: `8b2fb2e60a495989fbdd1c883a11d80dccad46100a0a17b7712cd6507b62213e`. Exact artifacts archived under `~/.appstoreconnect/builds/1794132459/`.
- Latest hosted workspace validation: **455 passed**, receipt `20261108-020908223-1625292`, excluding the known unrelated `selection_is_read_only_copyable_and_done_releases_focus` fixture. The unfiltered suite is not claimed green.
- Production cloud version `e4aee21f-997a-4de1-af1e-593d4baffecf`, source `beaf1a5`, is active. Canonical existing services and bindings were preserved through the unchanged deployment guard. All **483 backend tests passed**, including the upgrade-timeout lifetime regressions.
- Real production acceptance verified invalid bearer HTTP 401, paid-account WebSocket configuration, live partials, final transcript and final commit acknowledgment beyond ten seconds. Native desktop simulator without `NARI_API_KEY` passed live composer text, continuous reversal finish, deep-release locking and cancellation preserving the draft. The updated normal desktop simulator was reopened.
- Dedicated provider credential is stored only as a cloud secret. Existing desktop key was untouched, and temporary provisioning files were removed. No payment or balance top-up was performed. Pilot limits are 60 seconds audio, 120 seconds connection lifetime, three starts per minute and thirty per day per paid account.
- Apple build ID: `df914296-0490-45c2-94a3-818210a94984`. Upload `COMPLETE`, processing `VALID`, internal `IN_BETA_TESTING`, automatic notifications enabled, verified at about **02:22 Pacific**. External `READY_FOR_BETA_SUBMISSION` is not public-beta approval.
- Published en-US notes explain account-only cloud dictation and gestures. Physical iPhone microphone/runtime/frame-pacing validation remains outstanding.

## Build 1794130164, uploaded November 8, 2026 (Pacific)

- Includes shared Nari realtime dictation, actual microphone waveform, continuous pull/reverse completion, release-only deep-pull locking, and microphone/connection status above the composer input.
- Build-start source: `9567d38`. Concurrent documentation-only commit `bb1d93e` followed compilation. Existing unrelated tracked edits in `src/app/git_info.rs` and `src/app/modal_ownership_coverage.rs` were preserved. This was not a clean-tree build. Later concurrent agent changes are not claimed included.
- Signed iOS compilation passed, receipt `20261108-012924162-1301464`. Distribution signing and packaging were repeated successfully after a server reload interrupted packaging. ZIP CRC passed and app, bridge and both extensions carry build `1794130164`.
- Signed IPA SHA-256: `1c0409086923d9a7bd0907435c3b75fac10186c7fb8f2909126fdabac06f5f90`. Unstripped binary SHA-256: `db64d5e762ce6882d9b09028d217e3937772d9604ba8acc531f72dc114503c77`.
- IPA, unstripped binary, archive-time working patch and provenance manifest archived under `~/.appstoreconnect/builds/1794130164/`. The patch is an archive-time snapshot, not an atomic build-start snapshot. Voice source fingerprints remained unchanged through packaging.
- Latest focused validation: **91 voice tests passed**, receipt `20261108-012624004-1276822`; interaction coverage ledger passed, receipt `20261108-012629246-1277624`. Prior workspace validation: **447 passed, 14 ignored, one known unrelated overlay fixture excluded**, receipt `20261108-011940134-1242911`. The unfiltered workspace was not green.
- Uploaded at **01:34:36 Pacific** (`2026-11-08T09:34:36Z`), upload state `COMPLETE`. Apple build ID: `82d19f0d-99ec-4317-9bd0-0ce74140b5f7`.
- Verified Apple processing `VALID`, internal `IN_BETA_TESTING`, automatic notifications enabled. External state remains `READY_FOR_BETA_SUBMISSION`, not external approval.
- Published en-US TestFlight notes explaining gestures and status placement, requesting physical-iPhone validation, and explicitly disclosing that **iPhone Nari credentials still require device provisioning**. No personal desktop key is embedded and automatic phone credential provisioning is not implemented. Physical iOS voice runtime remains untested.

## Build 1796425580, uploaded December 4, 2026 (Pacific)

- Source: jcode-mobile `e9862c7` (ink product-object spinners, cached frames), jcode `f54fe43`. Built on the cloud VM, signed Apple Distribution.
- Upload processed to COMPLETE, added to Public Beta (https://testflight.apple.com/join/ZHSYwcyf) with notes. Beta review: WAITING_FOR_REVIEW at upload time.

## Build 1796429913, uploaded December 4, 2026 (Pacific)

- Source: jcode-mobile `8cea2f7` (iOS login survives app updates: Keychain item AfterFirstUnlockThisDeviceOnly, retry while locked), jcode `f54fe43`. Built on the cloud VM, signed Apple Distribution.
- Upload COMPLETE, added to Public Beta with notes. Beta review: WAITING_FOR_REVIEW at upload time.

## Build 1796450277, uploaded December 5, 2026 (UTC)

- Source: jcode-mobile `ca7c2e0` (same tree as the built commit `3ce39a9` plus the docs-only record of build 1796429913), jcode `f54fe43`. Built on the cloud VM, signed Apple Distribution. IPA SHA-256 `cde84de44e9f105931e70b3db967bd33f6db42302f0e7c945be3868fe38a23c4`.
- Left 30% of the chat pulls the session drawer open while the rest pages tabs, a rightward swipe on the input line opens an inline camera above the composer, the row under the input line hides while the keyboard is up, and live notices no longer jitter while streaming.
- Upload processed to COMPLETE, Apple build ID `f6443e69-651e-4339-a03f-5facf30c59de`, added to Public Beta with notes. Beta review: WAITING_FOR_REVIEW at upload time. The inline camera and both gestures are not accepted on a physical iPhone.
