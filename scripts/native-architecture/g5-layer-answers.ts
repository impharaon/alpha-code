// What the rules of `g5-layers.ts` find in the host: what is right where it stands and why, what nobody judged or moved yet, and the
// files another change works on. An entry counts for what it names and for nothing else: it fails the gate once that is gone.
import type { LayerAnswer, LayerList } from "./g5-layers"

/** Their findings are listed until the change is joined. */
export const OBSERVED: readonly string[] = ["composition/engine.rs", "composition/managed_engine.rs"]

export const ANSWERS: readonly LayerAnswer[] = [
  { file: "application/approvals.rs", fn: "follow_desk", found: "drops what submit_decision says", reason: "The card stays, and the next poll hands the answer over again." },
  { file: "application/approvals.rs", fn: "settle_leftovers", found: "drops what submit_desk_work says", reason: "`settles_at` is set before: follow_desk comes back to what is left after a while, as long as anything is." },
  { file: "application/automation.rs", fn: "automation_effect", found: "drops what follow_cloud_schedules says", reason: "Every poll of the automations asks the same again (poll_automations)." },
  { file: "application/automation.rs", fn: "record_unstarted", found: "drops what automation_job says", reason: "What is due stays due: the next attempt that gets no engine offers the record again." },
  { file: "application/automation/in_cloud.rs", fn: "fetch_cloud_files", found: "drops what follow_cloud_schedules says", reason: "look_at_schedules_now stands before it, so the next poll of the automations takes the look." },
  { file: "application/background.rs", fn: "finish_awaited", found: "drops what finish_models says", reason: "What a lane refuses of the stored models stays due, and the next poll offers it again." },
  { file: "application/background.rs", fn: "start", found: "starts a thread", reason: "The clock that wakes the host's own thread. It holds nothing of the host, ScheduleTicker ends and joins it as it is dropped, and one that does not start is told to whoever opens the host." },
  { file: "application/cloud.rs", fn: "archive_turns", found: "drops what submit_cloud says", reason: "The turns stay in `due`: the next one that ends takes them along." },
  { file: "application/cloud.rs", fn: "cloud_work", found: "drops what submit says", reason: "The lane drops the work with its Answer, whose end tells whoever asked that nothing was begun." },
  { file: "application/conversation.rs", fn: "edit_message", found: "drops what stop_call says", reason: "The edit itself is refused for the same reason a few lines on, and the window says why." },
  { file: "application/conversation.rs", fn: "look_at_named_file", found: "drops what submit says", reason: "Only says early what is found at the latest as the message goes out, when the file is looked at again." },
  { file: "application/conversation.rs", fn: "read_clips_again", found: "drops what attach_file says", reason: "The clip goes along without a transcript, as one nobody makes a transcript of." },
  { file: "application/conversation/composer.rs", fn: "read_offers", found: "drops what submit says", reason: "The list keeps what it had and asks again when it opens next." },
  { file: "application/conversation/looks.rs", fn: "open_picture", found: "drops what submit says", reason: "The picture is shown with the pixels of the small one." },
  { file: "application/conversation/unsent.rs", fn: "store_unsent", found: "drops what read_unsent says", reason: "The look stays due (Kept::is_to_look): the next poll offers it again." },
  { file: "application/customization.rs", fn: "drop_unseen_consents", found: "drops what submit says", reason: "The questions of closed windows stay in the view: the next look offers them again." },
  { file: "application/customization.rs", fn: "extensions_cleared", found: "drops what submit says", reason: "What comes with the application is installed by the next start as well." },
  { file: "application/customization.rs", fn: "go_by_engine", found: "drops what submit says", reason: "own_updates_go_on stays true: the next turn or the next catalog goes on with them." },
  { file: "application/customization.rs", fn: "reread_unread", found: "drops what reread_extensions says", reason: "The page says that it could not be read, and it is read again whenever the user comes there." },
  { file: "application/customization.rs", fn: "sweep_connectors", found: "drops what catch_up says", reason: "The host stays behind (is_behind): the next sweep offers it again." },
  { file: "application/data_clear/host.rs", fn: "ask_to_clear", found: "drops what submit says", reason: "How much would go is only said beside the question, which can be answered without it." },
  { file: "application/input.rs", fn: "handle_key", found: "drops what models_action says", reason: "A refused edit leaves the draft as it was, and that is what the window shows." },
  { file: "application/input.rs", fn: "replace_text", found: "drops what conversation_action says", reason: "A refused edit leaves the text as it was, and that is what the window shows." },
  { file: "application/settings.rs", fn: "observe_capability", found: "drops what submit says", reason: "What was read stays on the page, and opening the section reads it again." },
  { file: "application/settings/editors.rs", fn: "look_for_editors", found: "drops what submit says", reason: "The editors that are listed stay, and opening the page looks again." },
  { file: "application/settings_writer.rs", fn: "read_again", found: "drops what submit says", reason: "A look at what another program wrote: what is known stays, and coming back to the page looks again." },
  { file: "application/shell.rs", fn: "arrangement_returned", found: "drops what read_arrangement says", reason: "`is_known` stays false: the next poll reads it (follow_shell)." },
  { file: "application/shell.rs", fn: "follow_shell", found: "drops what read_arrangement says", reason: "`is_known` stays false: the next poll reads it." },
  { file: "application/sidecar_answers.rs", fn: "sends_video", found: "starts a thread", reason: "Counts as an answer of its own (AdmittedAnswer), so whoever empties the data root waits for it. The call it is for hears that none could be started." },
  { file: "application/startup.rs", fn: "finish_ledgers", found: "drops what restore_extensions says", reason: "What stays due is read by the next lines on this thread." },
  { file: "application/startup.rs", fn: "finish_ledgers", found: "drops what restore_schedule says", reason: "What stays due is read by the next lines on this thread." },
  { file: "application/startup.rs", fn: "finish_start", found: "drops what finish_models says", reason: "A part that a lane refuses stays due, and the next poll offers it again." },
  { file: "application/startup.rs", fn: "finish_start", found: "drops what restore_account says", reason: "A part that a lane refuses stays due, and the next poll offers it again." },
  { file: "application/startup.rs", fn: "finish_start", found: "drops what restore_kept says", reason: "A part that a lane refuses stays due, and the next poll offers it again." },
  { file: "application/startup.rs", fn: "restore_after_frame", found: "drops what restore_account says", reason: "A part that a lane refuses stays due, and the next poll offers it again." },
  { file: "application/startup.rs", fn: "restore_after_frame", found: "drops what restore_extensions says", reason: "A part that a lane refuses stays due, and the next poll offers it again." },
  { file: "application/startup.rs", fn: "restore_after_frame", found: "drops what restore_kept says", reason: "A part that a lane refuses stays due, and the next poll offers it again." },
  { file: "application/startup.rs", fn: "restore_after_frame", found: "drops what restore_layout says", reason: "A part that a lane refuses stays due, and the next poll offers it again." },
  { file: "application/startup.rs", fn: "restore_after_frame", found: "drops what restore_models says", reason: "A part that a lane refuses stays due, and the next poll offers it again." },
  { file: "application/startup.rs", fn: "restore_after_frame", found: "drops what restore_schedule says", reason: "A part that a lane refuses stays due, and the next poll offers it again." },
  { file: "application/workspace.rs", fn: "open_in_engine", found: "drops what submit says", reason: "The next message in the folder has the engine enter it in any case." },
  { file: "application/workspace.rs", fn: "restore_last_folder", found: "drops what submit says", reason: "The user chooses a folder, as they do without a last one." },
  { file: "application/workspace/unsaved.rs", fn: "store_unsaved", found: "drops what look_for_unsaved says", reason: "The look stays due (Kept::is_to_look): the next poll offers it again." },
  { file: "bindings/account.rs", fn: "loaded", found: "Loaded by reading.failed, reading.said", reason: "One Reading of the account service on the page: what was said last, else why nothing was." },
  { file: "bindings/conversation.rs", fn: "agent_view", found: "AgentView by id, name", reason: "The words for the agent a message ran in. PermissionTier and codepuppy-session name the modes; any other is shown by its own name, and nothing goes by it." },
  { file: "bindings/conversation.rs", fn: "approval_subject", found: "AskerView by asked.asker, facts.origin, part", reason: "Who asks is Asker of codepuppy-permissions. The rest is under which name they are known, as far as they have one." },
  { file: "bindings/conversation.rs", fn: "purse_view", found: "PurseView by access, has", reason: "Why the models of the platform cannot be used is PlatformAccess of codepuppy-models and is said first; what the account has is only told beside it." },
  { file: "bindings/conversation.rs", fn: "timeline_item", found: "TimelineItemView by row.message.role, row.part.content, text.text", reason: "Each kind of content has its row, and that of a text goes by who said it. Which comments a text carries codepuppy-session says (said)." },
  { file: "bindings/conversation.rs", fn: "tool_source", found: "ToolSourceView by owner, tool, tool.origin", reason: "Names each pair of provenance and origin the host verified (ADR-041), and none for a call that was reported without its tool. The page has a sign and words by it; what is allowed goes by the provenance itself." },
  { file: "bindings/settings.rs", fn: "memory_scope", found: "MemoryScopeView by project, scope", reason: "MemoryScope is the answer. That the project it names is the one of the window is only said in another word." },
  { file: "composition/computer.rs", fn: "start", found: "waits in a loop", reason: "The driver tells nobody that its endpoint is there. One wait of one start, over with the process or at its deadline; nothing is begun again." },
  { file: "composition/connectors.rs", fn: "listed_of", found: "ListedConnector by listed, listed.state", reason: "One answer of the engine in the words of codepuppy-extensions: a connector that is not listed has no state." },
  { file: "composition/connectors.rs", fn: "of_the_users", found: "EngineReadError by folder", reason: "Whose the connector is that has the name is what Registrations of codepuppy-extensions says (is_the_users)." },
  { file: "composition/connectors.rs", fn: "run", found: "EngineReadError by is_opening", reason: "Says for the other connectors of a folder what the engine said of that folder for the first." },
  { file: "composition/connectors.rs", fn: "to_sign_in", found: "EngineReadError by found, place, self", reason: "Whose the connector is that has the name is what Registrations of codepuppy-extensions says (is_the_users)." },
  { file: "composition/connectors.rs", fn: "to_sign_in", found: "EngineReadError by name, self", reason: "That the name was given to a connector of the user is what Registrations of codepuppy-extensions says (gives_way)." },
  { file: "composition/containers.rs", fn: "wait_gone", found: "EndState by left, ours", reason: "Whether one of its own containers is left when the wait for them is over. Whoever keeps what was told to end says so, and what follows is said by whoever asked." },
  { file: "composition/containers.rs", fn: "wait_gone", found: "waits in a loop", reason: "Joins what was given back: it is woken by each that is gone and stays no longer than GONE_WITHIN." },
  { file: "composition/documents/office.rs", fn: "need_office", found: "starts a thread", reason: "One at a time (Now::is_brought), Documents::close ends it and waits for it to the deadline it is given, and one that does not start is published as Failed." },
  { file: "composition/launches.rs", fn: "begin_egress", found: "ConnectorLaunchReply by minted, self.proxied", reason: "What the proxy says of the lease. Where there is no proxy there are no variables for one, as ConnectorWayOut itself has it." },
  { file: "composition/pinned_files.rs", fn: "ensure", found: "waits in a loop", reason: "Whoever wants a file that is being given up waits for the end of that, for as long as they want it." },
  { file: "composition/pinned_files.rs", fn: "ensure", found: "waits in a loop (2)", reason: "Whoever wants the file waits with the others for the one download, for as long as they want it. Nothing is fetched again." },
  { file: "composition/pinned_files.rs", fn: "join", found: "starts a thread", reason: "One for each file however many wait for it. The clear gate counts it as a writer, PinnedFiles::stop_and_wait ends it and waits for it, and one that does not start is told to who wanted the file." },
  { file: "composition/runtimes.rs", fn: "bring", found: "FetchEnd by fetch, files, files+file.id+fetch+here, resources", reason: "What RuntimesPort asks for: how the fetch ended, which PinnedFiles says. A file the installation does not pin is one it does not declare." },
  { file: "composition/runtimes.rs", fn: "on_disk", found: "OnDisk by file, self.files, unpacked", reason: "What RuntimesPort asks for: what lies on the disk. What is done about it codepuppy-settings says." },
  { file: "composition/terminals.rs", fn: "terms", found: "PtyError by answer", reason: "That the folder does not answer is what restat_within says, in the error a shell that does not start has." },
  { file: "recovery.rs", fn: "press", found: "starts a thread", reason: "The window before there is an application, and so before there is a runtime. One press at a time (going), and one that does not start shows as a press that failed." },
  { file: "waiting.rs", fn: "go_on", found: "starts a thread", reason: "The window of a launch that waits for another process, before there is a runtime. One that does not start ends the window with its error." },
]

/** Not judged, or judged and not moved. What is found besides fails: the list only gets shorter, but for what a rule finds that has
 *  learned to see more. */
export const UNSETTLED: LayerList = {
  "application/automation.rs": [
    "cloud_jobs_heard: drops what automation_job says",
  ],
  "application/cloud.rs": [
    "cloud_effect: drops what follow_account_cloud says",
  ],
  "application/conversation.rs": [
    "chat_gone: drops what send_control says",
  ],
  "application/conversation/files.rs": [
    "note_files: drops what submit says",
  ],
  "application/conversation/sending.rs": [
    "look_for_lost: drops what submit says",
  ],
  "application/customization.rs": [
    "follow_plugin_code: drops what queue says",
  ],
  "application/models.rs": [
    "carry_models_outcome: drops what keep_catalog_file says",
    "models_effect: drops what queue says",
    "models_cleared: drops what queue says",
    "engine_registered: drops what queue says",
    "hand_over_keys: drops what submit says",
    "abort_staged_op: drops what submit says",
    "register_own_models: drops what submit says",
    "look_at_endpoints: drops what submit says",
    "look_at_endpoints: drops what submit says (2)",
  ],
  "application/startup.rs": [
    "resume_background_schedule: drops what restore_schedule says",
  ],
  "application/system/alerts.rs": [
    "turn_over: drops what tell_user says",
    "tell_of_approvals: drops what tell_user says",
    "tell_of_jobs: drops what tell_user says",
    "chats_backed_up: drops what tell_user says",
    "tell: drops what tell_user says",
  ],
  "application/system/welcome.rs": [
    "leave_guide: drops what submit says",
  ],
  "application/workspace.rs": [
    "takes_folder: drops what submit says",
  ],
  "bindings/account.rs": [
    "page_props: AccountViewState by is_unread, reading, shown, shown+shown_reads+locale",
    "menu_props: MenuAccount by is_unread, reading, shown, snapshot.summary",
    "state: AccountViewState by snapshot, snapshot.sign_in_pending, snapshot.summary",
  ],
  "bindings/automation.rs": [
    "side: SideList by shown.view, summary",
    "reading: Reading by plan, said.schedule, said.time",
    "task_view: TaskState by id+self.now, known",
  ],
  "bindings/automation/run.rs": [
    "run_sheet: RunLeft by run, sheet",
  ],
  "bindings/chat_installs.rs": [
    "now: Now by package, self.ledger",
  ],
  "bindings/cloud_task.rs": [
    "step_of_run: CloudTaskCancel by is_stop_asked, run.is_stopping",
    "step: CloudTaskStep by shown.page.step, shown.run",
  ],
  "bindings/models.rs": [
    // No press asks this: only tests do, and what they prove is not what `conversation/sending.rs` decides of a send.
    "check_send: SendCheck by draft, models",
    "readiness: Readiness by models.choices, models.engine.facts",
  ],
  "bindings/pictures.rs": [
    "standing: PictureStanding by file+on_shelf, picture.outcome, unsaved",
  ],
  "bindings/providers.rs": [
    "rows: KeyView by mark, self.keys.stored",
  ],
  "bindings/settings.rs": [
    "capability_view: CapabilityDocumentStatus by saving, stored.text, text",
  ],
  "bindings/tool_rules.rs": [
    "held: RulesHeld by inventory.managed, inventory.user",
  ],
  "composition/connectors.rs": [
    "add: FollowUp by action, engine+name+folder",
    "add: FollowUp by after, engine+name+folder, next",
    "wait_for_user: AuthorizationFailure by course, self, turn",
    "authorize_in_turn: AuthorizationFailure by self, turn",
    "connect: waits in a loop",
  ],
  "composition/containers.rs": [
    "ready: waits in a loop",
  ],
  "composition/documents/checks.rs": [
    "admitted: DeferredCheckState by admission, check.notification, check.request.path",
  ],
  "composition/launches.rs": [
    "answer: ConnectorLaunchReply by asked, by.programs, self.computer, self.reach.containers+around, self.services",
  ],
}
