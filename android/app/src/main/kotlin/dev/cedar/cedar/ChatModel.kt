package dev.cedar.cedar

import android.content.Context
import android.net.Uri
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import dev.cedar.cedar.ui.readAttachments
import dev.cedar.core.AgentRef
import dev.cedar.core.Approval
import dev.cedar.core.AttachmentInfo
import dev.cedar.core.ChatClient
import dev.cedar.core.ChatException
import dev.cedar.core.ClarifyAnswer
import dev.cedar.core.FollowUpSuggestion
import dev.cedar.core.SkillCatalog
import dev.cedar.core.SlashCommands
import dev.cedar.core.Followup
import dev.cedar.core.FollowupChoice
import dev.cedar.core.Feedback
import dev.cedar.core.FeedbackChoice
import dev.cedar.core.LimitationReport
import dev.cedar.core.MessageDraft
import dev.cedar.core.OutboxItem
import dev.cedar.core.Notice
import dev.cedar.core.OutgoingAttachment
import dev.cedar.core.Plan
import dev.cedar.core.Questions
import dev.cedar.core.TranscriptItem
import dev.cedar.core.Turn
import dev.cedar.core.TurnStatus
import dev.cedar.core.TurnTranscript
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import java.util.TimeZone
import java.util.UUID
import kotlin.math.min
import kotlin.math.pow

/** One conversation's turns, kept up to date from the server's event streams (iOS/Cedar/Features/Chat/ChatModel.swift). */
class ChatModel(private val app: AppModel, conversationId: String? = null) {
    /** Stable identity, also used as the selection key while the chat is still a draft. */
    val key: String = UUID.randomUUID().toString()
    var conversationId by mutableStateOf(conversationId)
        private set
    var turns by mutableStateOf<List<TurnTranscript>>(emptyList())
        private set

    /**
     * A private chat: in no list, not remembered, and deleted when it is left (see
     * [AppModel.left]). Chosen before the first message; after that it is what the server says.
     */
    var isPrivate by mutableStateOf(false)

    /** The agent whose run this conversation is, once the server said. */
    var agent by mutableStateOf<AgentRef?>(null)
        private set

    /**
     * What was decided about the follow-ups the turns suggested, by turn and tool call
     * ([followup]); a suggestion without an entry is still open.
     */
    private var followups by mutableStateOf<Map<String, Followup>>(emptyMap())

    /** The suggestions a decision is on its way for, and why the last one for each failed. */
    private var decidingFollowups by mutableStateOf<Set<String>>(emptySet())
    private var followupErrors by mutableStateOf<Map<String, String>>(emptyMap())

    /**
     * What was decided about what the turns reported they could not do, by turn and tool call
     * ([limitation]); a report without an entry is still open.
     */
    private var limitations by mutableStateOf<Map<String, Feedback>>(emptyMap())
    private var decidingLimitations by mutableStateOf<Set<String>>(emptySet())
    private var limitationErrors by mutableStateOf<Map<String, String>>(emptyMap())

    /** The message being sent, shown until the server accepts it, and the files that went with it. */
    var pendingPrompt by mutableStateOf<String?>(null)
        private set
    var pendingAttachments by mutableStateOf<List<AttachmentInfo>>(emptyList())
        private set
    var isLoading by mutableStateOf(false)
        private set
    var errorMessage by mutableStateOf<String?>(null)
    var draft by mutableStateOf("")

    /** The server's skills, for the message box's slash commands; loaded when the message box first shows. */
    var skillCatalog by mutableStateOf(SkillCatalog.EMPTY)
        private set
    private var skillsLoaded = false

    /** Files picked to go with the next message, and whether picked files are still being read. */
    var attachments by mutableStateOf<List<OutgoingAttachment>>(emptyList())
        private set
    var isAddingAttachments by mutableStateOf(false)
        private set

    private val followers = mutableMapOf<String, Job>()
    private var loading: Job? = null

    /** Its conversation was created by sending from here, not opened from a list. */
    private var startedHere = false

    val client: ChatClient? get() = app.client
    val isActive: Boolean get() = pendingPrompt != null || turns.any { it.isActive }

    /**
     * The first message was refused. No list has the conversation, as it is still empty, but the text and
     * files are back in the message box: [AppModel.newChat] leads back to them.
     */
    val isUnsent: Boolean
        get() = startedHere && !isPrivate && !isActive && turns.isEmpty() && (draft.isNotEmpty() || attachments.isNotEmpty())

    /** Not while the draft is only skill commands, with nothing asked (see [SlashCommands.onlyCommands]). */
    val canSend: Boolean get() = !isActive && !isAddingAttachments && draft.isNotBlank() && !SlashCommands.onlyCommands(draft, skillCatalog)

    /**
     * Whether the model new messages go to takes images: the one picked in Settings, or the server's default; while the
     * server picks the model, whether any model does (an image then goes to one that takes it). Documents (PDF, Word,
     * Excel, PowerPoint) go with any model.
     */
    val acceptsImages: Boolean get() = app.acceptsImages

    /** The questions the last turn asked, until a later turn answers them. */
    val openQuestions: Questions?
        get() {
            val last = turns.lastOrNull() ?: return null
            if (last.isActive || !last.turn.needsAnswer) return null
            return last.questions
        }

    // Loading

    /** Loads the conversation when first shown. */
    fun start() {
        if (conversationId == null || turns.isNotEmpty() || loading != null) return
        isLoading = true
        loading = app.scope.launch {
            reload()
            isLoading = false
            loading = null
        }
    }

    /** Reads the conversation from the server and follows any turn not seen yet. */
    suspend fun reload() {
        val id = conversationId ?: return
        val client = client ?: return
        try {
            val detail = client.conversation(id)
            isPrivate = detail.conversation.isPrivate
            app.remember(detail.conversation)
            agent = detail.agent
            followups = detail.followups.associateBy { followupKey(it.turnId, it.callId) }
            limitations = detail.limitations.filter { it.turnId != null }.associateBy { followupKey(it.turnId.orEmpty(), it.callId) }
            sync(detail.turns)
            errorMessage = null
        } catch (e: CancellationException) {
            throw e
        } catch (e: ChatException.Api) {
            errorMessage = if (e.status == 404) app.text().getString(R.string.conversation_gone) else app.describe(e)
        } catch (e: Exception) {
            errorMessage = app.describe(e)
        }
    }

    /** Adds turns this chat hasn't seen and replays their events; refreshes the ones it has, in case a stream was missed. */
    private fun sync(fresh: List<Turn>) {
        for (turn in fresh.sortedBy { it.seq }) {
            val existing = transcript(turn.id)
            if (existing != null) {
                if (existing.isActive && turn.status.isTerminal) {
                    // It ended without the stream saying so: read what's left, then take the server's final state.
                    follow(turn.id)
                    update(turn.id) { it.copy(turn = turn) }
                }
            } else {
                turns = turns + TurnTranscript(turn)
                follow(turn.id)
            }
        }
    }

    /** A response ended somewhere: if here, make sure its stream was read to the end. */
    fun noticed(notice: Notice) {
        if (notice.conversationId != conversationId) return
        val existing = transcript(notice.turnId)
        if (existing != null && existing.isActive && followers[notice.turnId] == null) {
            follow(notice.turnId)
        } else if (existing == null) {
            // Sent from another device: pick it up.
            app.scope.launch { reload() }
        }
    }

    fun stopStreaming() {
        followers.values.forEach { it.cancel() }
        followers.clear()
    }

    /**
     * Streams a turn's events into its transcript until the run ends, reconnecting after dropped
     * connections (from the last event seen, so nothing is applied twice).
     */
    private fun follow(turnId: String) {
        if (followers[turnId] != null) return
        followers[turnId] = app.scope.launch {
            var failures = 0
            while (true) {
                val client = client ?: break
                val after = transcript(turnId)?.lastSeq ?: break
                try {
                    client.turnEvents(turnId, after).collect { event ->
                        update(turnId) { it.apply(event) }
                        failures = 0
                    }
                    if (transcript(turnId)?.isActive != true) break
                    // The stream closed before the run ended: see where the turn is.
                    val id = conversationId
                    if (id != null) {
                        val turn = client.conversation(id).turns.firstOrNull { it.id == turnId }
                        if (turn != null && turn.status.isTerminal) {
                            val last = transcript(turnId)?.lastSeq ?: 0
                            client.turnEvents(turnId, last).collect { event -> update(turnId) { it.apply(event) } }
                            update(turnId) { if (it.isActive) it.copy(turn = turn) else it }
                            break
                        }
                    }
                } catch (e: CancellationException) {
                    throw e
                } catch (e: ChatException.Api) {
                    if (e.status == 404) {
                        val gone = app.text().getString(R.string.response_gone)
                        update(turnId) { it.copy(turn = it.turn.copy(status = TurnStatus.FAILED, error = gone)) }
                        break
                    }
                    failures += 1
                    if (failures >= 3) errorMessage = app.describe(e)
                } catch (e: Exception) {
                    failures += 1
                    if (failures >= 3) errorMessage = app.describe(e)
                }
                delay((min(30.0, 2.0.pow(min(failures, 5))) * 1000).toLong())
            }
            followers.remove(turnId)
            val id = conversationId
            if (transcript(turnId)?.isActive == false && id != null) {
                errorMessage = null
                app.turnDidEnd(id)
            }
        }
    }

    private fun transcript(turnId: String): TurnTranscript? = turns.firstOrNull { it.id == turnId }

    private fun update(turnId: String, change: (TurnTranscript) -> TurnTranscript) {
        turns = turns.map { if (it.id == turnId) change(it) else it }
    }

    // Attachments

    /**
     * Reads picked files (photos or documents) and adds the ones that fit, reporting the first that doesn't.
     * [done] runs once they are read (the camera's photo is deleted then).
     */
    fun addFiles(context: Context, uris: List<Uri>, done: () -> Unit = {}) {
        if (uris.isEmpty()) return
        isAddingAttachments = true
        app.scope.launch {
            val (files, problem) = readAttachments(context, uris, attachments, acceptsImages)
            attachments = files
            isAddingAttachments = false
            done()
            problem?.let { errorMessage = it }
        }
    }

    fun removeAttachment(file: OutgoingAttachment) {
        attachments = attachments.filter { it.id != file.id }
    }

    // Slash commands

    /** Loads the server's skills once; without them a `/` is just text. */
    fun loadSkills() {
        if (skillsLoaded) return
        val client = client ?: return
        skillsLoaded = true
        app.scope.launch {
            try {
                skillCatalog = client.skills()
            } catch (e: CancellationException) {
                throw e
            } catch (_: Exception) {
                // No slash commands, then; the message box works as before.
            }
        }
    }

    // Sending

    fun send() {
        val text = draft.trim()
        if (!canSend) return
        val files = attachments
        draft = ""
        attachments = emptyList()
        app.scope.launch {
            if (!send(text, files)) {
                draft = MessageDraft.putBack(text, draft)
                attachments = files
            }
        }
    }

    /** Sends `text`, with `files`, as the next message. Returns whether the server took it. */
    suspend fun send(text: String, files: List<OutgoingAttachment> = emptyList()): Boolean {
        if (isActive) return false
        val client = app.client ?: run {
            errorMessage = app.describe(ChatException.NotConfigured)
            return false
        }
        pendingPrompt = text
        pendingAttachments = files.map { it.info }
        errorMessage = null
        val settings = app.settings
        try {
            val id = conversationId ?: client.createConversation(private = isPrivate).let { created ->
                conversationId = created.id
                startedHere = true
                // No list will have a private chat: its screen knows it from here.
                if (created.isPrivate) app.remember(created)
                app.chatDidStart(this, created.id)
                created.id
            }
            val turn = client.send(id, ChatClient.SendMessage(
                content = text,
                // While the server picks the model, a pick saved earlier is not sent.
                model = settings.model.ifEmpty { null }.takeIf { app.modelSelection },
                reasoning = settings.reasoning.ifEmpty { null }.takeIf { app.modelSelection },
                plan = settings.plan.ifEmpty { null },
                planConfirm = settings.planConfirm.ifEmpty { null },
                // The agent answers, and formats, in the user's locale.
                locale = app.locale,
                // "Today" and "tomorrow" are the user's, not the server's.
                timezone = java.util.TimeZone.getDefault().id,
                attachments = files.takeIf { it.isNotEmpty() }?.map { it.upload },
                // `/name` at the start invokes skills; the text goes as typed.
                skills = SlashCommands.invoked(text, skillCatalog).takeIf { it.isNotEmpty() },
            ))
            turns = turns + TurnTranscript(turn)
            follow(turn.id)
            app.scope.launch { app.refresh() }
            return true
        } catch (e: CancellationException) {
            throw e
        } catch (e: Exception) {
            errorMessage = app.describe(e)
            if ((e as? ChatException.Api)?.status == 409) {
                // A response is running, most likely started from another device: show it.
                reload()
            }
            return false
        } finally {
            pendingPrompt = null
            pendingAttachments = emptyList()
        }
    }

    /** Answers the open clarifying questions. */
    fun answer(questions: Questions, answers: List<ClarifyAnswer.Answer>) {
        val text = app.text()
        val answer = ClarifyAnswer.text(
            questions, answers,
            other = { text.getString(R.string.clarify_other, it) },
            noPreference = text.getString(R.string.clarify_no_preference),
        )
        app.scope.launch { send(answer) }
    }

    fun stop() {
        val active = turns.lastOrNull { it.isActive } ?: return
        val client = client ?: return
        app.scope.launch {
            try {
                client.cancel(active.id)
            } catch (e: ChatException.Api) {
                // 409: already finished; the stream will deliver the terminal event.
                if (e.status != 409) errorMessage = app.describe(e)
            } catch (e: CancellationException) {
                throw e
            } catch (e: Exception) {
                errorMessage = app.describe(e)
            }
        }
    }

    // What Cedar could not do, and what waits for approval

    /** What was decided about a report a turn's tool call made; `null` while it is open. */
    fun limitation(turnId: String, callId: String): Feedback? = limitations[followupKey(turnId, callId)]

    fun isDecidingLimitation(turnId: String, callId: String): Boolean = followupKey(turnId, callId) in decidingLimitations

    fun limitationError(turnId: String, callId: String): String? = limitationErrors[followupKey(turnId, callId)]

    /**
     * Sends a report as feedback, which keeps it on the person's server, or dismisses it. The
     * first decision stands, so the answer may be one made on another device.
     */
    fun decideLimitation(turnId: String, callId: String, report: LimitationReport, send: Boolean, comment: String) {
        val client = client ?: return
        val key = followupKey(turnId, callId)
        if (key in decidingLimitations || key in limitations) return
        decidingLimitations = decidingLimitations + key
        limitationErrors = limitationErrors - key
        val choice = if (send) FeedbackChoice.Send(report, comment) else FeedbackChoice.Dismiss
        app.scope.launch {
            try {
                limitations = limitations + (key to client.decideLimitation(turnId, callId, choice).feedback)
            } catch (e: CancellationException) {
                throw e
            } catch (e: Exception) {
                limitationErrors = limitationErrors + (key to app.describe(e))
            } finally {
                decidingLimitations = decidingLimitations - key
            }
        }
    }

    /** A call one of the turns had held, as the outbox has it now; asked for the first time it is drawn. */
    fun heldCall(id: String): OutboxItem? {
        app.loadHeldCall(id)
        return app.heldCall(id)
    }

    fun isHeldCallGone(id: String): Boolean = app.isHeldCallGone(id)

    fun isDecidingHeldCall(id: String): Boolean = app.isDecidingHeldCall(id)

    fun heldCallError(id: String): String? = app.heldCallError(id)

    fun decideHeldCall(id: String, approve: Boolean) = app.decideHeldCall(id, approve)

    // Follow-ups

    private fun followupKey(turnId: String, callId: String): String = "$turnId/$callId"

    /** What was decided about the follow-up a turn's tool call suggested; `null` while it is open. */
    fun followup(turnId: String, callId: String): Followup? = followups[followupKey(turnId, callId)]

    fun isDecidingFollowup(turnId: String, callId: String): Boolean = followupKey(turnId, callId) in decidingFollowups

    /** Why the last decision about it didn't go through, in the server's words. */
    fun followupError(turnId: String, callId: String): String? = followupErrors[followupKey(turnId, callId)]

    /**
     * Sets a suggested follow-up up (a one-off agent, at its time in this device's zone) or
     * dismisses it. The first decision stands, so the answer may be one made on another device.
     */
    fun decideFollowup(turnId: String, callId: String, suggestion: FollowUpSuggestion, accept: Boolean) {
        val client = client ?: return
        val key = followupKey(turnId, callId)
        if (key in decidingFollowups || key in followups) return
        decidingFollowups = decidingFollowups + key
        followupErrors = followupErrors - key
        val choice = if (accept) {
            FollowupChoice.Accept(suggestion.title, suggestion.prompt, suggestion.atText, TimeZone.getDefault().id)
        } else {
            FollowupChoice.Dismiss
        }
        app.scope.launch {
            try {
                val decided = client.decideFollowup(turnId, callId, choice)
                followups = followups + (key to decided.followup)
                // The agent it became is in the list from now on, and can be opened from the card.
                decided.agent?.let { app.put(it) }
            } catch (e: CancellationException) {
                throw e
            } catch (e: Exception) {
                // The server's own words: the time has passed, there are too many agents.
                followupErrors = followupErrors + (key to app.describe(e))
            } finally {
                decidingFollowups = decidingFollowups - key
            }
        }
    }

    /** Opens the agent a follow-up became. */
    fun openAgent(id: String) = app.openAgent(id)

    // Plans and approvals

    fun decide(approval: Approval, turn: TurnTranscript, decision: String) {
        val client = client ?: return
        app.scope.launch {
            try {
                client.decideApproval(turn.id, approval.id, decision)
                // The stream brings `approval.resolved`; until then, show the choice.
                update(turn.id) { t ->
                    t.copy(items = t.items.map { item ->
                        if (item is TranscriptItem.ApprovalItem && item.approval.id == approval.id && item.approval.isPending) {
                            TranscriptItem.ApprovalItem(item.approval.copy(decision = decision, by = "user"))
                        } else item
                    })
                }
            } catch (e: ChatException.Api) {
                // 409: no longer waiting; the stream has, or will have, the outcome.
                if (e.status != 409) errorMessage = app.describe(e)
            } catch (e: CancellationException) {
                throw e
            } catch (e: Exception) {
                errorMessage = app.describe(e)
            }
        }
    }

    fun agree(plan: Plan, turn: TurnTranscript) {
        val client = client ?: return
        app.scope.launch {
            try {
                client.answerPlan(turn.id, plan.steps)
            } catch (e: ChatException.Api) {
                if (e.status != 409) errorMessage = app.describe(e)
            } catch (e: CancellationException) {
                throw e
            } catch (e: Exception) {
                errorMessage = app.describe(e)
            }
        }
    }
}
