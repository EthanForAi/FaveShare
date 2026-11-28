# Test plan: nearby invites (FaveShare 1.1)

Requirements (agreed with the product owner, 27 November 2026):

1. Both devices are online when device A sends the invitation.
2. Any device can invite another device on the same Wi-Fi into its group.
3. Device B shows the invitation and can tap Accept.
4. B joins only after its user accepts.
5. A device belongs to one group at a time.
6. Any device can leave its group at any time.
7. Linking your own devices: changed on 27 November 2026 — "Add my device" now works by invitation
   too (one device invites, the other taps Accept, they become My devices and sync everything,
   Only me included). The QR code stays as a fallback.
8. After a device is removed it shows the same start screen as a new device (with a short note),
   including "Add my device" and "Invite to shared group" (the section formerly "Nearby").

Safety measures from the design review: both screens show the same two-digit number; the
group secret changes by itself after a device leaves or is removed (groups made by an invite);
an invited device shows one invitation at a time, at most 10 per 10 minutes, and ignores a
device it declined for 10 minutes; Only me favorites never reach other people.

Columns: **Level** = where it runs (`crypto` = `lp-crypto` unit tests, `node` = `lp-node/tests/invites.rs`
end to end over loopback TCP with real Noise and SQLite, `swift` = Swift package tests, `app` =
app build / screenshots, `device` = on the owner's Mac and iPhones). **Result** is filled in by the run.

## A. Protocol and security (crypto)

| ID | Case | Expected result | Level | Test |
|---|---|---|---|---|
| CRY-01 | A invites B, B accepts | B gets a welcome whose log lists B as a **new person**; both channels show the same number (0–99) | crypto | `invites::accepted_invite_makes_a_new_person` |
| CRY-02 | B declines / is busy | A reads `Declined` / `Busy` | crypto | `invites::declined_and_busy_reach_the_inviter` |
| CRY-03 | B never answers | A's wait ends with `Timeout` | crypto | `invites::no_answer_times_out` |
| CRY-04 | A device in the middle relays both sides | The two handshakes have different hashes, so A and B see numbers that match only by a 1-in-100 accident | crypto | `invites::device_in_the_middle_sees_different_numbers` |
| CRY-05 | B accepts with keys other than its handshake key | A refuses (`Invalid`), nothing is added | crypto | `invites::accept_with_another_key_is_refused` |
| CRY-06 | The inviter is not a member of the log it sends | B refuses the welcome (`Protocol`), joins nothing | crypto | `invites::welcome_from_a_non_member_is_refused` |
| CRY-07 | Two members change the secret at the same moment (same epoch) | Both end on the same configuration (larger hash wins), `auto` kept | crypto | `invites::concurrent_password_changes_converge` |
| CRY-08 | Older configurations | `auto` is absent from the CBOR when false; old configs decode as not auto | crypto | `invites::auto_flag_is_optional_in_cbor` |
| CRY-10 | "Add my device" invitation | B joins A's person; B refuses a welcome that makes it something else than what it accepted (my device vs new person) | crypto | `invites::my_device_invite_joins_the_inviters_person` |
| CRY-09 | Existing join, Noise, membership tests | All still pass | crypto | `cargo test -p lp-crypto` |

## B. Invite flow end to end (node)

| ID | Case | Expected result | Level | Test |
|---|---|---|---|---|
| INV-01 | A and B in no group; A invites B | No group exists until B accepts; after Accept both are in one new group with a random password nobody needs (`auto_password`, no "Show password") | node | `invite_without_groups_makes_one_and_shares_team_only` |
| INV-02 | Number shown | B's invitation number equals A's | node | same |
| INV-03 | B accepts with a name | B is a new person with that name; Team favorites reach B, Only me favorites do not; neither device lists the other under Nearby any more | node | same |
| INV-04 | B declines | Nothing changes on either device; A hears "declined" | node | `decline_changes_nothing_and_mutes_the_inviter` |
| INV-05 | A asks again right after a decline | Declined at once, no second prompt on B | node | same |
| INV-06 | Nobody answers within the time limit (2 min; 3 s in tests) | B's prompt disappears (`InviteClosed`), A hears "no answer" | node | `unanswered_invitation_expires_on_both_sides` |
| INV-07 | B answers after it expired | Refused (`NotFound`), B stays where it was | node | same |
| INV-08 | A withdraws the invitation | B's prompt disappears at once; answering it is refused | node | `withdrawn_invitation_disappears` |
| INV-09 | C invites B while A's invitation is showing | C hears "busy"; B still shows only A's | node | `second_invitation_while_one_is_showing_is_busy` |
| INV-10 | Nearby list | Lists other devices only; not this device, not members of this group, not devices without invite support (1.0); marks devices in another group | node | `nearby_list_shows_only_invitable_devices` |
| INV-11 | A invites a device already in its group (stale list) | A hears "already in your group"; no prompt on B | node | `inviting_a_member_says_already_member` |
| INV-12 | B is in its own group (with its Mac and a teammate) and accepts | B signs out of the old group first (its Mac sees it leave and keeps its group), then joins A's | node | `accepting_leaves_the_current_group_first` |
| INV-13 | B shared a Team collection in its old group | After joining A's group that collection is Only me; A never receives it | node | same |
| INV-14 | A removes B from a group made by an invite | The password and group secret change by themselves (new epoch); no "change the password" banner | node | `removal_changes_the_secret_and_the_removed_device_can_be_invited_again` |
| INV-15 | Removed device | Keeps listening and advertising (without a group tag) and can be invited again; joins the current epoch | node | same |
| INV-16 | C leaves on its own | The remaining member with the smallest device id changes the secret; all remaining members agree | node | `leaving_changes_the_secret_too` |
| INV-17 | B's app is closed / unknown id | Inviting fails at once; no group is made | node | `offline_device_cannot_be_invited` |
| INV-18 | No Wi-Fi on A / on B | A: `NetworkNotAllowed`; B is not advertised and cannot be reached | node | `no_network_no_invites` |
| INV-19 | 11 invitations in 10 minutes | The first 10 are shown, the 11th is not answered | node | `too_many_invitations_are_refused` |
| INV-20 | A second device of a person invites into a password group | Works (any member can invite); the inviter's person and people are named; the typed password stays; a later removal does **not** change it by itself and shows the banner instead | node | `invite_into_a_password_group` |
| INV-22 | A (no group) invites B as "my device" | B shows it as "my device"; after Accept both are one person; Only me favorites sync both ways; B's name does not rename the person | node | `my_device_invitation_links_and_syncs_everything` |
| INV-21 | Existing behaviour | All earlier end-to-end tests pass (joining with password or code, leaving, removal, sync, files, history) — two assertions updated: a removed device is still advertised without `g`, TXT has `i` | node | `cargo test --workspace` |

## C. Apps (Swift packages, builds, screens)

| ID | Case | Expected result | Level |
|---|---|---|---|
| APP-01 | Bonjour TXT `i=1` | `DiscoveryTXT.endpoint` sets `acceptsInvites`; FFI peer carries kind, model and `invites` | swift (`DiscoveryTXTTests`) |
| APP-02 | Two real cores in one process: A invites B, B accepts through `RustCore` | B joins; A gets `.inviteAnswered(.joined)`; B gets `.inviteReceived` then `.inviteClosed` | swift (`LoopbackTests.testNearbyInviteJoins`) |
| APP-03 | MockCore invite simulation | Invite → `.inviteAnswered(.joined)`; answering an incoming invite joins; a wrong id throws | swift (`MockCoreTests`) |
| APP-04 | iPhone app builds (Debug, simulator) and Mac app builds (Direct and App Store) | Build succeeds, no new warnings in the changed files | app |
| APP-05 | All existing Swift package, Mac unit and iPhone unit tests | Pass | swift / app |
| APP-06 | Translations | Every new string exists in all 21 languages in the iPhone and Mac catalogs with the same placeholders | app (script) |
| APP-07 | Screens: Nearby section, Inviting (number), Invitation prompt, with and without the "leaves its current group" warning | Rendered in light and dark; no clipped text | app (screenshots) |
| APP-09 | Removed device | Shows the start screen (Scan a code, Find my devices, Add my device, Invite to shared group, first device) with "was removed" note; Mac shows the no-group cards | app (screenshots) |
| APP-10 | "Add my device" by invitation | Home screen and Devices › My devices offer it; prompt says it becomes one of the inviter's own devices and shares Only me; no name field | app (screenshots) |
| APP-08 | Group made by an invite | No password card / password step; "Add my device" QR still shown | app (screenshots) |

## D. On the owner's devices (Mac + two iPhones on the same Wi-Fi)

| ID | Case | Expected result | Level |
|---|---|---|---|
| DEV-01 | iPhone 15 lists the Mac under Nearby (and the other way) | Shown by model with its four-digit code | device |
| DEV-02 | Invite from one device, Accept on the other | Same number on both; joined within a few seconds; the toast says so | device |
| DEV-03 | Decline | Inviter shows "said no"; nothing changes | device |
| DEV-04 | Leave on the iPhone | It leaves; the others see it leave; it can be invited again | device |
| DEV-05 | My devices still pair with "Add my device" (QR) | Unchanged | device |

## E. My devices and Shared group as two memberships (1.1, `docs/design-shared-groups.md`)

| ID | Case | Expected result | Level | Test |
|---|---|---|---|---|
| SG-01 | A and B are My devices; A invites C | B joins the shared group by itself; C's Team favorites reach B; Only me never reaches C | node | `shared_groups::my_other_device_joins_with_me` |
| SG-02 | C invites A (A linked with B) | A and B both join C's group and stay linked | node | `shared_groups::whole_person_joins_even_a_device_that_was_offline`, `invites::accepting_moves_my_whole_person_to_the_new_group` |
| SG-03 | B is offline when A accepts | B joins as soon as it syncs with A again | node | same |
| SG-04 | B leaves the shared group | A leaves too; A and B stay linked and keep syncing; C sees both go | node | `shared_groups::leaving_takes_all_my_devices_and_keeps_them_linked` |
| SG-05 | A unlinks B | B leaves My devices and the shared group; A stays in it | node | `shared_groups::unlinking_a_device_takes_it_out_of_the_shared_group` |
| SG-06 | Transitive linking; device linked later | A-B, then B adds D: D is the same person and joins the shared group by itself | node | `shared_groups::devices_linked_later_are_the_same_person_and_join_too` |
| SG-07 | Equal devices | B (not the device that joined) can invite someone | node | `shared_groups::any_of_my_devices_can_invite` |
| SG-08 | Teammate removes my person | All my devices leave the shared group; My devices stay linked | node | `leaving::remove_person_removes_all_their_devices` |
| SG-09 | A device in the shared group claims my person but is not in My devices | Not treated as mine (never gets Only me) | crypto | `people_both_view::shared_group_cannot_make_a_device_mine` |
| SG-10 | Person rules in a shared group | Founder names its person; a new person joins with its own id; nobody joins another existing person | crypto | `shared_groups::people_in_a_shared_group` |
| SG-11 | Old paths ("Invite family" code, group password as a new person) | The joiner goes into the shared group (made on demand), never into My devices | node | `e2e::team_members_see_shared_collections_only`, `clipboard`, `leaving` |
| SG-12 | Apps | "Shared group" section; "Leave shared group" with confirmation; translations in 20 languages | app | builds, unit and UI tests |

## F. Ask to join (1.2, owner 28 November 2026; `docs/design-shared-groups.md`)

| ID | Case | Expected result | Level | Test |
|---|---|---|---|---|
| ASK-01 | Member with My devices only; new device asks with a typed name | Prompt shows the typed name and the same number; Accept makes a shared group and admits the asker as a new person; Team favorites flow, Only me does not | node | `ask_to_join::accept_admits_a_new_person_into_a_shared_group_made_for_it` |
| ASK-02 | No typed name | Prompt shows the model ("iPhone 17", or "Mac"), never the device name | node | `ask_to_join::without_a_typed_name_the_prompt_shows_the_model_never_the_device_name` |
| ASK-03 | Member already in a shared group with a teammate | Asker becomes a third person; the teammate sees it | node | `ask_to_join::accept_into_an_existing_shared_group_reaches_teammates` |
| ASK-04 | Decline; ask again | Declined; second one Declined without a prompt | node | `ask_to_join::decline_changes_nothing_and_mutes_the_asker` |
| ASK-05 | Asker cancels; member answers late | Prompt closes; NotFound; no answer event | node | `ask_to_join::cancelling_withdraws_the_prompt` |
| ASK-06 | Nobody answers | Prompt closes after the timeout; asker NoAnswer | node | `ask_to_join::unanswered_request_expires_on_both_sides` |
| ASK-07 | Second asker; invitation prompt showing; request showing and an invitation arrives | Busy each time; one prompt on screen | node | `ask_to_join::second_asker_and_an_invitation_prompt_make_it_busy` |
| ASK-08 | Asker with an offline device of its own | Whole person admitted; the offline device joins when back | node | `ask_to_join::asker_with_own_devices_moves_its_whole_person_and_the_offline_device_follows` |
| ASK-09 | Asker in another shared group | Leaves it (the old group sees it removed) | node | `ask_to_join::asker_in_another_shared_group_leaves_it` |
| ASK-10 | Two people with two devices each; phone asks phone | All four in one shared group, two persons; My devices unchanged | node | `ask_to_join::four_devices_two_people_phone_asks_phone` |
| ASK-11 | Member / asker shuts down mid-request | NoAnswer / prompt withdrawn, nothing admitted | node | `ask_to_join::member_shutdown_mid_request_ends_with_no_answer`, `asker_shutdown_withdraws_the_request` |
| ASK-12 | Repeated requests from one device; window of 10 | 4th from one device Busy; 11th per window closed before the handshake | node | `ask_to_join::repeated_requests_from_one_device_hear_busy`, `ask::tests::the_request_window_slides` |
| ASK-13 | Claims: member's person or device, teammate's person or device | Refused before any prompt; nothing added | node | `ask_to_join::requests_claiming_a_person_they_cannot_be_are_refused` |
| ASK-14 | After Accept: other keys, other person | Refused; nothing added | node, crypto | `ask_to_join::changing_who_it_is_after_accept_is_refused`, `ask_to_join::info_that_differs_from_the_request_is_refused` |
| ASK-15 | Older build: no `j`; `j` but unknown preamble | Not offered / Invalid; error within 5 s, no hang | node | `ask_to_join::older_builds_without_the_key_or_the_preamble` |
| ASK-16 | `j=1` only in a group and while advertising | No group, paused, background, removed, left → no `j`; My devices or shared group only → `j=1` | node | `ask_to_join::discovery_flag_follows_group_and_gate` |
| ASK-17 | Already a member; member left its group | AlreadyMember; Failed | node | `ask_to_join::already_member_and_a_member_that_left_its_group` |
| ASK-18 | Protocol: answers, versions, welcome checks, claim table | As sent; another version Refused; a welcome admitting it as someone else refused | crypto | `tests::ask_to_join::*` |
| ASK-19 | FFI and Swift adapter | Same flow and events through `LocalPocketNode` and `RustCore`; `canAskToJoin`, TXT `j` parsed | ffi, swift | `release_features::ask_to_join_and_its_events_through_the_ffi`, `AskToJoinBridgeTests`, `MappingTests`, `DiscoveryTests.testJoinRequestFlag` |
| ASK-20 | Teammates removed only as a whole person | `remove_member` of a teammate's device is Invalid; `remove_person` works | node, ffi, swift | `four_devices_membership::other_persons_mac_cannot_remove_my_phone_alone` and the above |
