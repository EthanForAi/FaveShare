# Join/removal port to Android and Windows (aw-join)

Goal: bring the 2026-11-28 decisions (invitations and Ask to join only; no password, QR or
change-password; teammates removed only as a whole person) to the Kotlin apps, matching the
Apple implementation in the four-device-tests worktree (read only).

## Log

- Step 1 (l10n): applied the Apple catalogs' changes (base four-device HEAD -> its working
  tree) to this branch's iOS and Mac catalogs at JSON level (keeps this branch's Android/PC
  keys); regenerated Compose strings. Android.xcstrings: dropped overrides of removed iPhone
  strings and the QR camera strings; added the "This phone stops syncing ... ask to join."
  override in all 21 languages (first two sentences from the old Android wording, last from
  the new iPhone translation).
- Step 2 (core interface, FakeCore, shared states): FaveCore gains askToJoin /
  cancelJoinRequest / pendingJoinRequest / answerJoinRequest and CoreEvent.JoinRequest*;
  NearbyDevice.canAskToJoin, PeerEndpoint.acceptsJoinRequests, Outgoing/IncomingJoinRequest;
  GroupSecret.random() (32 chars, SecureRandom) for createGroup. RustFaveCore: TODO stubs
  (throw "not available yet"; pendingJoinRequest returns null). FakeCore: full simulation —
  one prompt at a time (Busy), 10-minute decline mute, answer timeout (NO_ANSWER), cancel,
  teammates (addTeammate), removeMember refuses a teammate's device, removePerson, and two
  fakes linked with `joinTarget` for an end-to-end ask/accept. DevicesState: ask-to-join state,
  busy, whole-person removal only; password/code calls removed. OnboardingState: no password or
  QR steps; create with a random secret. Tests: 12 DevicesState + 3 Onboarding, all pass.
- Step 3 (Android): removed Scanner.kt, QrCodes.kt, CameraX/ZXing, the CAMERA permission and the
  faveshare://join deep link; PasswordField/StrengthMeter/PasswordStrength; Add a device sheet,
  device code, change-password sheet and the password nudge. Onboarding = Add my device / Invite
  to shared group / Ask to join / This is my first device (create with a name only).
  AppModel: incomingJoin/outgoingJoin, joinable, busy (one at a time), askToJoin (keeps an
  answer that arrives before the call returns), cancelOutgoingJoin, answerJoinRequest,
  joinOutcomeText, createGroup(personName), isMine, removePerson; removeDevice ignores a
  teammate's device. Devices: "Ask to join" on nearby rows in a shared group, "Remove <person>…"
  for teammates, no per-device menu on teammate rows; JoinRequestPromptSheet /
  AskingToJoinSheet over everything. Discovery TXT j=1 → acceptsJoinRequests.
  Tests: AppModelTest +6, new Robolectric Compose JoinScreensTest (5, runs on the JVM);
  instrumented ScreensUiTest updated (compiles; not run, no emulator in phase 1).
- Step 4 (Windows): DevicesModel without PasswordStrength / reveal / change / invite codes /
  password join; createGroup(personName) with GroupSecret; ask-to-join state like the Mac;
  confirmRemove ignores a teammate's device. DevicesScreen: no PasswordCard, AddDeviceCard,
  InviteSheet/QR (qrcodegen dropped), JoinGroupCard; ConnectByAddressCard, AskToJoinCard
  (welcome "Ask to join"), AskingToJoinSheet, JoinRequestPromptSheet, "Remove <person>…".
  WinText pcKeys follow the catalog. Tests: ScreensUiTest 40 (new: teammate removal, ask from
  Devices, cancel, prompt accept/decline, onboarding ask, two fakes ask/accept), LogicTest.
  RealCoreIntegrationTest still pairs by the core's (now internal) password: TODO phase 2.
- Step 5 (docs): test-plan-cross-platform.md v0.2 — no password precondition; matrix D/N/J;
  XP-PAIR-D rows = "Add my device" nearby invitation; XP-PAIR-PW → XP-PAIR-J (Ask to join);
  XP-PAIR-X, -100 (lock-out), -116/-117 (device codes), XP-DEV-031/-035 retired; new
  XP-PAIR-J-100…106 (busy, decline mute, timeout, cancel, j=1 listing, whole person, claimed
  person) and XP-DEV-RM-T-* (teammates only as a person); counts 66 PAIR / 28 DEV / 262 total.
- Gate: `./gradlew :core:check :shared:check :android:testDebugUnitTest :windows:test` green
  (core 23, shared 47, android 38, windows 112 tests); l10n --check for both exports clean;
  `:android:compileDebugAndroidTestKotlin` compiles (instrumented tests not run).

## Phase 2 (needs the core "Ask to join" commit)

1. Merge the core commit; `scripts/build-core-kotlin.sh debug` to regenerate the UniFFI bindings.
2. RustFaveCore: askToJoin / cancelJoinRequest / pendingJoinRequest / answerJoinRequest to the
   node; map FfiEvent.JoinRequestReceived/Closed/Answered (Mapping.kt); FfiNearbyDevice.canAskToJoin
   in Map.nearby; PeerEndpoint.acceptsJoinRequests → FfiPeer.joinRequests in Map.peer; error
   wording for ask failures (as for invite: unreachable → "Couldn't reach that device…";
   answer NotFound → closed). removeMember now refuses a teammate's device (Invalid).
3. Discovery advertising: the core's discoveryInfo TXT gains j=1 (nothing to do in the apps
   if they publish the core's TXT map as is — check Android NSD and Windows JmDNS).
4. Tests on the real core: RealCoreTest / RealCoreIntegrationTest / RealCoreDeviceTest /
   CrossDeviceTest pair by invitation or Ask to join instead of password + device code.
5. XpAgent: commands for askToJoin / pendingJoinRequest / answerJoinRequest / cancelJoinRequest
   / removePerson (match XPAgent.swift if it gains them); scripts/xp/conductor.py: join_pair by
   D (Add my device invite), N, J; drop P/C/X; rerun the four-app harness.
6. Run instrumented Android tests (ScreensUiTest updated for no password / Ask to join).

## Phase 2 log

- Merged main b53347f (e7e7027). Catalogs: 3-way JSON merge — main's side plus this branch's
  own changes (Android/PC kinds, wording), no key conflicts; DevicesScreen.swift = main;
  test_catalog.py = main's `Expected (why)` TAG + our one-line Kotlin `@Test fun`;
  docs/test-cases.md regenerated. Kotlin strings regenerated; both l10n --checks clean.
- Bindings regenerated (build-core-kotlin.sh debug). RustFaveCore: askToJoin (unreachable /
  old peer → "Couldn't reach that device…", as Apple), cancel/pending/answerJoinRequest;
  Mapping: FfiEvent.JoinRequest* (Closed and Joined also reload members/sync, as Apple),
  canAskToJoin, FfiPeer.joinRequests. Both apps publish the core's TXT map as is, so j=1 needs
  no app change. RealCoreTest: pairing by "Add my device" invitation and by Ask to join
  (decline, mute, withdraw, accept, teammate removeMember refused, removePerson) — pass.
- Sheet-scope bug (the Mac lesson), found in both Kotlin apps: Accept on the join-request
  (and invitation) prompt ran in the sheet's own coroutine scope; the core emits
  JoinRequestClosed / InviteClosed while the answer is still working, which removes the sheet
  and cancelled the rest (no reload, no "<name> joined your shared group" toast). Fixed: prompt
  answers and Cancel invitation / Cancel request run in the app scope (AppModel.scope /
  AppEnv.scope); Windows cancelOutgoingJoin takes the shown request. Remove-person / remove
  dialogs already pass the captured value (checked). Tests with a SlowCore (answer returns 300
  ms after the close): Android JoinScreensTest.acceptSurvivesTheSheetClosingUnderIt and Windows
  ScreensUiTest.acceptSurvivesTheSheetClosingUnderIt — both fail with the old code, pass now;
  plus Android cancelRequestWithdrawsIt.
- Real-core app tests: Windows RealCoreIntegrationTest pairs two desktop cores by "Add my
  device" invitation through DevicesModel (the lp-CLI peer test keeps the core-level password
  path: `lp` has no invitation commands). Android: androidpeer gains INFO / NEARBY / INVITE /
  ANSWER / ACCEPTJOIN / DECLINEJOIN; CrossDeviceTest pairs by invitation (mine) and by Ask to
  join (teammate); RealCoreDeviceTest uses a random secret. connectedDebugAndroidTest on
  emulator-5554 (wavumi35, already running — another session's, left running): 24 pass, the 2
  CrossDeviceTest cases skip by assumption there; scripts/android-cross-device.sh: both OK.
- Gate so far: cargo test --workspace + lp-sync testkit green; build-core.sh / build-core-kotlin.sh
  debug; Swift packages (Kit 316, Platform 169, RustCore 235) green; Mac unit 241 green; iOS unit
  170 + UI 32 with 1 failure (Build5UITests.testAcceptWithoutSubscription… — first UI test on a
  fresh simulator, passed 2/2 on rerun: launch timing); Gradle core/shared/android/windows green;
  connectedDebugAndroidTest + android-cross-device.sh green; l10n checks clean.
- XP harness: Mac+Windows pair 12/12. Full four-app run hit flaky "Couldn't reach" on
  invitations sent by the Mac/iPhone: their real Bonjour results replace the static record
  (peersChanged is the whole list). Conductor now waits for i=1/j=1 and re-shows + retries.
  Final full run was in progress at hand-back (results in scratch xp4).
- Final full four-app run (pair g4 team remove): 144 pass, 0 fail, 6 not run (I→I / A→A need a second phone). emulator-5580 and XP iPhone shut down.
