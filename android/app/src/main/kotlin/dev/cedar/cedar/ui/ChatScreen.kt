package dev.cedar.cedar.ui

import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material.icons.automirrored.outlined.KeyboardArrowRight
import androidx.compose.material.icons.filled.Add
import androidx.compose.material.icons.filled.ArrowUpward
import androidx.compose.material.icons.filled.Close
import androidx.compose.material.icons.filled.MoreVert
import androidx.compose.material.icons.filled.Star
import androidx.compose.material.icons.filled.Stop
import androidx.compose.material.icons.outlined.Description
import androidx.compose.material.icons.outlined.Folder
import androidx.compose.material.icons.outlined.Image
import androidx.compose.material.icons.outlined.OpenInBrowser
import androidx.compose.material.icons.outlined.Share
import androidx.compose.material.icons.outlined.SmartToy
import androidx.compose.material.icons.outlined.StarBorder
import androidx.compose.material.icons.outlined.VisibilityOff
import androidx.compose.material.icons.outlined.WarningAmber
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.FilledIconButton
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.IconButtonDefaults
import androidx.compose.material3.IconToggleButton
import androidx.compose.material3.LocalContentColor
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.TopAppBar
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.TextRange
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.OffsetMapping
import androidx.compose.ui.text.input.TextFieldValue
import androidx.compose.ui.text.input.TransformedText
import androidx.compose.ui.text.input.VisualTransformation
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import dev.cedar.cedar.AppModel
import dev.cedar.cedar.ChatModel
import dev.cedar.cedar.R
import dev.cedar.core.AgentRef
import dev.cedar.core.AttachmentInfo
import dev.cedar.core.OutgoingAttachment
import dev.cedar.core.SkillCatalog
import dev.cedar.core.SlashCommands
import dev.cedar.core.TurnStatus
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch

/**
 * Tells TalkBack, wherever its focus is, when the response being watched needs the person or is
 * over. The steps on the way go unspoken, and so does a response that was over when it was opened.
 */
@Composable
private fun Announcements(chat: ChatModel) {
    val view = LocalView.current
    val turn = chat.turns.lastOrNull() ?: return
    var watched by remember(chat) { mutableStateOf<String?>(null) }
    val message = when {
        turn.pendingApproval != null && turn.isActive -> R.string.waiting_approval
        turn.awaitingPlan != null && turn.isActive -> R.string.waiting_plan
        turn.isActive -> null
        turn.turn.status == TurnStatus.FAILED -> R.string.run_failed
        turn.turn.status == TurnStatus.CANCELLED -> R.string.outcome_stopped
        turn.turn.needsAnswer -> R.string.needs_your_answer
        else -> R.string.cedar_answered
    }?.let { stringResource(it) }
    LaunchedEffect(turn.id, turn.isActive, turn.pendingApproval?.id, message) {
        if (turn.isActive) watched = turn.id
        if (message == null || watched != turn.id) return@LaunchedEffect
        // An event replayed on opening is followed by the one that settles it.
        delay(400)
        view.announceForAccessibility(message)
    }
}

/** A conversation: its turns as they stream in, and the composer (iOS/Cedar/Features/Chat/ChatView.swift). */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun ChatScreen(app: AppModel, chat: ChatModel, onBack: (() -> Unit)?) {
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    var starError by remember { mutableStateOf<String?>(null) }
    var showingFiles by remember { mutableStateOf(false) }
    var showingContribute by remember { mutableStateOf(false) }
    var showingMore by remember { mutableStateOf(false) }
    var makingAgent by remember { mutableStateOf<Job?>(null) }
    var agentError by remember { mutableStateOf<String?>(null) }
    val listState = rememberLazyListState()

    LaunchedEffect(chat) { chat.start() }
    LaunchedEffect(chat.conversationId) { chat.conversationId?.let { if (app.conversation(it) != null) app.markSeen(it) } }

    val conversationId = chat.conversationId
    val newChat = stringResource(R.string.new_chat)
    // A private chat is named as one, not by what was written in it: the title also shows in Recents.
    val title = stringResource(R.string.private_chat).takeIf { chat.isPrivate }
        ?: conversationId?.let { app.conversation(it) }?.titleOr(newChat)
        ?: chat.turns.firstOrNull()?.prompt?.lineSequence()?.firstOrNull { it.isNotBlank() }?.trim()?.let { if (it.length > 80) it.take(80) + "…" else it }
        ?: newChat
    val webURL = conversationId?.let { id -> app.client?.webURL(id) }
    val openQuestions = chat.openQuestions
    // The agent this conversation is a run of: the server's word, or what the list knew of it.
    val conversation = conversationId?.let { app.conversation(it) }
    val agent = chat.agent ?: conversation?.let { c -> c.scheduleId?.let { id -> AgentRef(id, c.scheduleTitle ?: app.agent(id)?.title.orEmpty()) } }
    // A finished chat can become an agent; an agent's own run can't.
    // A private chat can't: it isn't kept, and can't be starred or contributed either.
    val canMakeAgent = conversationId != null && agent == null && !chat.isActive && !chat.isPrivate && chat.turns.any { it.turn.status == TurnStatus.COMPLETED }

    Announcements(chat)

    // Keep the newest content in view as it arrives.
    val signature = listOf(chat.turns.size, chat.turns.lastOrNull()?.lastSeq ?: 0, if (chat.pendingPrompt == null) 0 else 1, if (openQuestions == null) 0 else 1)
    LaunchedEffect(signature) {
        val count = listState.layoutInfo.totalItemsCount
        if (count > 0) listState.animateScrollToItem(count - 1)
    }

    Scaffold(
        topBar = {
            TopAppBar(
                title = { Text(title, maxLines = 1, overflow = TextOverflow.Ellipsis) },
                navigationIcon = {
                    if (onBack != null) IconButton(onClick = onBack) { Icon(Icons.AutoMirrored.Filled.ArrowBack, stringResource(R.string.back)) }
                },
                actions = {
                    // Before the first message, on a server that has them: make this chat a private one.
                    if (conversationId == null && chat.pendingPrompt == null && app.serverHasPrivateChats) {
                        IconToggleButton(checked = chat.isPrivate, onCheckedChange = { chat.isPrivate = it }) {
                            Icon(
                                Icons.Outlined.VisibilityOff,
                                stringResource(R.string.private_chat),
                                tint = if (chat.isPrivate) MaterialTheme.colorScheme.primary else LocalContentColor.current,
                            )
                        }
                    }
                    if (conversationId != null && !chat.isPrivate) {
                        val starred = app.isStarred(conversationId)
                        IconButton(onClick = {
                            scope.launch {
                                try {
                                    app.setStarred(conversationId, !starred)
                                } catch (e: kotlinx.coroutines.CancellationException) {
                                    throw e
                                } catch (e: Exception) {
                                    starError = context.describe(e)
                                }
                            }
                        }) {
                            if (starred) {
                                Icon(Icons.Filled.Star, stringResource(R.string.unstar), tint = CedarColors.star)
                            } else {
                                Icon(Icons.Outlined.StarBorder, stringResource(R.string.star))
                            }
                        }
                    }
                    if (conversationId != null && app.serverHasContributions && !chat.isPrivate) {
                        IconButton(onClick = { showingContribute = true }) { Icon(Icons.Outlined.Share, stringResource(R.string.contribute_this_conversation)) }
                    }
                    if (conversationId != null && chat.client != null) {
                        IconButton(onClick = { showingFiles = true }) { Icon(Icons.Outlined.Folder, stringResource(R.string.files)) }
                    }
                    if (webURL != null || canMakeAgent) {
                        Box {
                            IconButton(onClick = { showingMore = true }) { Icon(Icons.Filled.MoreVert, stringResource(R.string.more)) }
                            DropdownMenu(expanded = showingMore, onDismissRequest = { showingMore = false }) {
                                if (canMakeAgent) {
                                    DropdownMenuItem(
                                        text = { Text(stringResource(R.string.make_agent)) },
                                        leadingIcon = { Icon(Icons.Outlined.SmartToy, null) },
                                        onClick = {
                                            showingMore = false
                                            // The server writes one prompt out of the conversation; the form opens with it.
                                            makingAgent = scope.launch {
                                                try {
                                                    app.makeAgent(conversationId)
                                                } catch (e: kotlinx.coroutines.CancellationException) {
                                                    throw e
                                                } catch (e: Exception) {
                                                    agentError = context.describe(e)
                                                } finally {
                                                    makingAgent = null
                                                }
                                            }
                                        },
                                    )
                                }
                                if (webURL != null) {
                                    DropdownMenuItem(
                                        text = { Text(stringResource(R.string.open_on_the_web)) },
                                        leadingIcon = { Icon(Icons.Outlined.OpenInBrowser, null) },
                                        onClick = {
                                            showingMore = false
                                            openUrl(context, webURL)
                                        },
                                    )
                                }
                            }
                        }
                    }
                },
            )
        },
        bottomBar = { Composer(chat) },
    ) { padding ->
        Column(Modifier.padding(padding).fillMaxSize(), horizontalAlignment = Alignment.CenterHorizontally) {
            // A private chat says so for as long as it is open, and can be ended from here.
            if (chat.isPrivate) PrivateNote(started = conversationId != null, onEnd = { app.selection = null })
            if (agent != null) AgentBadge(agent.title) { app.openAgent(agent.id) }
            LazyColumn(
                state = listState,
                modifier = Modifier.widthIn(max = 820.dp).fillMaxSize(),
                contentPadding = androidx.compose.foundation.layout.PaddingValues(horizontal = 16.dp, vertical = 12.dp),
                verticalArrangement = Arrangement.spacedBy(20.dp),
            ) {
                if (chat.turns.isEmpty() && chat.pendingPrompt == null) {
                    if (chat.isLoading) {
                        item { Loading(Modifier.padding(top = 40.dp)) }
                    } else if (conversationId == null) {
                        item { Greeting() }
                    }
                }
                items(chat.turns, key = { it.id }) { turn ->
                    TurnView(turn, chat, webURL, isLast = turn.id == chat.turns.lastOrNull()?.id)
                }
                if (openQuestions != null && chat.pendingPrompt == null) {
                    // A fresh form for each turn's questions.
                    item(key = "questions-${chat.turns.lastOrNull()?.id}") {
                        QuestionsView(openQuestions) { answers -> chat.answer(openQuestions, answers) }
                    }
                }
                chat.pendingPrompt?.let { pending ->
                    item(key = "pending") {
                        Column(verticalArrangement = Arrangement.spacedBy(12.dp)) {
                            UserBubble(pending, chat.pendingAttachments)
                            CircularProgressIndicator(Modifier.size(20.dp).padding(start = 4.dp), strokeWidth = 2.dp)
                        }
                    }
                }
                chat.errorMessage?.let { error ->
                    item(key = "error") { ErrorBanner(error) { chat.errorMessage = null } }
                }
            }
        }
    }
    ErrorDialog(stringResource(R.string.could_not_change_star), starError) { starError = null }
    ErrorDialog(stringResource(R.string.could_not_do_that), agentError) { agentError = null }
    makingAgent?.let { job ->
        AlertDialog(
            onDismissRequest = {},
            title = { Text(stringResource(R.string.make_agent)) },
            text = {
                Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                    CircularProgressIndicator(Modifier.size(22.dp), strokeWidth = 2.dp)
                    Text(stringResource(R.string.make_agent_working))
                }
            },
            confirmButton = { TextButton(onClick = { job.cancel() }) { Text(stringResource(R.string.cancel)) } },
        )
    }
    val client = chat.client
    if (showingContribute && conversationId != null) {
        ContributeDialog(app, conversationId) { showingContribute = false }
    }
    if (showingFiles && conversationId != null && client != null) {
        WorkspaceFilesDialog(client, conversationId) { showingFiles = false }
    }
}

/** Over an agent's run: whose it is. A tap opens the agent. */
@Composable
private fun AgentBadge(title: String, onClick: () -> Unit) {
    Row(
        Modifier
            .padding(top = 4.dp, bottom = 2.dp)
            .clip(RoundedCornerShape(ChipRadius))
            .background(MaterialTheme.colorScheme.primary.copy(alpha = 0.12f))
            .clickable(onClickLabel = stringResource(R.string.open_agent), onClick = onClick)
            .padding(horizontal = 12.dp, vertical = 6.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(6.dp),
    ) {
        Icon(Icons.Outlined.SmartToy, null, Modifier.size(14.dp), tint = MaterialTheme.colorScheme.primary)
        Text(
            title.ifBlank { stringResource(R.string.agent) },
            style = MaterialTheme.typography.labelMedium,
            fontWeight = FontWeight.SemiBold,
            color = MaterialTheme.colorScheme.primary,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
            modifier = Modifier.widthIn(max = 260.dp),
        )
        Icon(Icons.AutoMirrored.Outlined.KeyboardArrowRight, null, Modifier.size(14.dp), tint = MaterialTheme.colorScheme.primary)
    }
}

/** Over a private chat: what that means, and the way out of it once it has started. */
@Composable
private fun PrivateNote(started: Boolean, onEnd: () -> Unit) {
    Row(
        Modifier
            .fillMaxWidth()
            .background(MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.5f))
            .padding(horizontal = 14.dp, vertical = 8.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(10.dp),
    ) {
        Icon(Icons.Outlined.VisibilityOff, null, Modifier.size(16.dp), tint = MaterialTheme.colorScheme.primary)
        Text(
            stringResource(if (started) R.string.private_chat_open_note else R.string.private_chat_note),
            style = MaterialTheme.typography.bodySmall,
            color = CedarColors.secondaryText,
            modifier = Modifier.weight(1f),
        )
        if (started) TextButton(onClick = onEnd) { Text(stringResource(R.string.private_chat_end)) }
    }
}

@Composable
private fun Greeting() {
    Column(Modifier.fillMaxWidth().padding(top = 72.dp, start = 16.dp, end = 16.dp), horizontalAlignment = Alignment.CenterHorizontally) {
        CedarBadge()
        Spacer(Modifier.size(20.dp))
        Text(
            stringResource(R.string.greeting_title),
            style = MaterialTheme.typography.titleLarge,
            fontWeight = FontWeight.SemiBold,
            textAlign = TextAlign.Center,
        )
        Spacer(Modifier.size(8.dp))
        Text(
            stringResource(R.string.greeting_text),
            style = MaterialTheme.typography.bodyMedium,
            color = CedarColors.secondaryText,
            textAlign = TextAlign.Center,
            modifier = Modifier.widthIn(max = 340.dp),
        )
    }
}

@Composable
fun UserBubble(text: String, attachments: List<AttachmentInfo> = emptyList()) {
    Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.End) {
        Spacer(Modifier.size(48.dp))
        Column(
            Modifier
                .clip(RoundedCornerShape(CardRadius))
                .background(CedarColors.bubble)
                .padding(horizontal = 15.dp, vertical = 10.dp),
            horizontalAlignment = Alignment.End,
            verticalArrangement = Arrangement.spacedBy(6.dp),
        ) {
            SelectionContainer { Text(text, color = CedarColors.onBubble) }
            if (attachments.isNotEmpty()) {
                Row(Modifier.horizontalScroll(rememberScrollState()), horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                    attachments.forEach { file ->
                        Row(
                            // Its kind and its name are read as one.
                            Modifier.clip(RoundedCornerShape(ChipRadius)).background(MaterialTheme.colorScheme.surfaceContainerHighest).padding(horizontal = 8.dp, vertical = 4.dp)
                                .semantics(mergeDescendants = true) {},
                            verticalAlignment = Alignment.CenterVertically,
                        ) {
                            Icon(
                                if (file.isImage) Icons.Outlined.Image else Icons.Outlined.Description, null, Modifier.size(14.dp),
                                tint = CedarColors.onBubble,
                            )
                            Spacer(Modifier.size(4.dp))
                            // A document says what it is (DOCX, XLSX, PPTX, PDF) before its name.
                            file.kind?.let { kind ->
                                Text(kind, style = MaterialTheme.typography.labelSmall, fontWeight = FontWeight.SemiBold, maxLines = 1, color = CedarColors.onBubble)
                                Spacer(Modifier.size(4.dp))
                            }
                            Text(file.name, style = MaterialTheme.typography.labelSmall, maxLines = 1, color = CedarColors.onBubble)
                        }
                    }
                }
            }
        }
    }
}

@Composable
private fun ErrorBanner(message: String, dismiss: () -> Unit) {
    Row(
        Modifier
            .fillMaxWidth()
            .clip(RoundedCornerShape(CardRadius))
            .background(CedarColors.error.copy(alpha = 0.1f))
            .border(1.dp, CedarColors.error.copy(alpha = 0.25f), RoundedCornerShape(CardRadius))
            .padding(12.dp),
        verticalAlignment = Alignment.Top,
    ) {
        Icon(Icons.Outlined.WarningAmber, null, Modifier.size(18.dp), tint = CedarColors.error)
        Spacer(Modifier.size(8.dp))
        Text(message, Modifier.weight(1f), style = MaterialTheme.typography.bodySmall, color = CedarColors.error)
        IconButton(onClick = dismiss, modifier = Modifier.size(24.dp)) { Icon(Icons.Filled.Close, stringResource(R.string.dismiss), tint = CedarColors.error) }
    }
}

/**
 * Colours the slash commands in a draft (`/csv-report`, each a skill the server has) in the
 * accent colour, on a tint of it: what the message will invoke. The text itself is unchanged.
 */
private class SkillCommandColors(private val catalog: SkillCatalog, private val accent: Color) : VisualTransformation {
    override fun filter(text: AnnotatedString): TransformedText {
        val commands = SlashCommands.commands(text.text, catalog)
        if (commands.isEmpty()) return TransformedText(text, OffsetMapping.Identity)
        val styled = AnnotatedString.Builder(text).apply {
            val style = SpanStyle(color = accent, background = accent.copy(alpha = 0.12f))
            commands.forEach { addStyle(style, it.start, it.end) }
        }.toAnnotatedString()
        return TransformedText(styled, OffsetMapping.Identity)
    }

    override fun equals(other: Any?): Boolean = other is SkillCommandColors && other.catalog == catalog && other.accent == accent

    override fun hashCode(): Int = 31 * catalog.hashCode() + accent.hashCode()
}

/** The skills a `/` in the message box could be, above it: tap one to invoke it. */
@Composable
private fun SkillSuggestions(skills: List<SkillCatalog.Skill>, pick: (SkillCatalog.Skill) -> Unit) {
    val label = stringResource(R.string.skills)
    Column(
        Modifier.fillMaxWidth()
            .surfaceCard()
            .heightIn(max = 220.dp)
            .verticalScroll(rememberScrollState())
            .semantics { contentDescription = label },
    ) {
        skills.forEachIndexed { i, skill ->
            Column(Modifier.fillMaxWidth().clickable { pick(skill) }.padding(horizontal = 12.dp, vertical = 8.dp)) {
                Text("/${skill.name}", style = MaterialTheme.typography.bodyMedium, fontWeight = FontWeight.Medium, color = MaterialTheme.colorScheme.primary)
                if (skill.description.isNotEmpty()) {
                    Text(skill.description, style = MaterialTheme.typography.bodySmall, color = CedarColors.secondaryText, maxLines = 2, overflow = TextOverflow.Ellipsis)
                }
            }
            if (i < skills.lastIndex) HorizontalDivider(Modifier.padding(start = 12.dp), color = MaterialTheme.colorScheme.outlineVariant)
        }
    }
}

@Composable
private fun Composer(chat: ChatModel) {
    val context = LocalContext.current
    var menu by remember { mutableStateOf(false) }
    var field by remember { mutableStateOf(TextFieldValue(chat.draft)) }
    val pickers = rememberAttachPickers(
        onPicked = { uris, done -> chat.addFiles(context, uris, done) },
        onError = { chat.errorMessage = it },
    )
    Surface(color = MaterialTheme.colorScheme.background) {
        Column(
            Modifier.fillMaxWidth().navigationBarsPadding().imePadding().padding(start = 12.dp, end = 12.dp, top = 4.dp, bottom = 8.dp),
            verticalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            if (chat.attachments.isNotEmpty()) {
                Row(Modifier.horizontalScroll(rememberScrollState()), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    chat.attachments.forEach { file -> AttachmentChip(file) { chat.removeAttachment(file) } }
                }
            }
            // The draft with its caret, so a picked skill replaces the `/name` being typed. A
            // draft changed elsewhere (sent, put back after a failure) takes the caret to its end.
            LaunchedEffect(Unit) { chat.loadSkills() }
            val shown = if (field.text == chat.draft) field else TextFieldValue(chat.draft, TextRange(chat.draft.length))
            val query = if (shown.selection.collapsed) SlashCommands.query(shown.text, shown.selection.end) else null
            val suggestions = query?.let { SlashCommands.suggestions(chat.skillCatalog, it.prefix) }.orEmpty()
            if (query != null && suggestions.isNotEmpty()) {
                SkillSuggestions(suggestions) { skill ->
                    val (text, caret) = SlashCommands.complete(shown.text, query, skill.name)
                    field = TextFieldValue(text, TextRange(caret))
                    chat.draft = text
                }
            }
            // A floating field: attach, the text, and send in one rounded card.
            Row(
                Modifier.fillMaxWidth().surfaceCard().padding(5.dp),
                verticalAlignment = Alignment.Bottom,
                horizontalArrangement = Arrangement.spacedBy(6.dp),
            ) {
                Box {
                    FilledIconButton(
                        onClick = { menu = true },
                        enabled = !chat.isActive && !chat.isAddingAttachments && chat.attachments.size < OutgoingAttachment.MAX_FILES,
                        modifier = Modifier.size(36.dp),
                        shape = RoundedCornerShape(ChipRadius),
                        colors = IconButtonDefaults.filledIconButtonColors(
                            containerColor = MaterialTheme.colorScheme.surfaceContainerHighest,
                            contentColor = CedarColors.secondaryText,
                            disabledContainerColor = MaterialTheme.colorScheme.surfaceContainerHighest,
                        ),
                    ) {
                        if (chat.isAddingAttachments) {
                            CircularProgressIndicator(Modifier.size(18.dp), strokeWidth = 2.dp)
                        } else {
                            Icon(
                                Icons.Filled.Add,
                                stringResource(if (chat.acceptsImages) R.string.attach_images_or_documents else R.string.attach_documents),
                            )
                        }
                    }
                    DropdownMenu(expanded = menu, onDismissRequest = { menu = false }) {
                        pickers.MenuItems(chat.acceptsImages) { menu = false }
                    }
                }
                val placeholder = stringResource(if (chat.openQuestions == null) R.string.message_placeholder else R.string.answer_placeholder)
                val textStyle = MaterialTheme.typography.bodyLarge
                val accent = MaterialTheme.colorScheme.primary
                val commandColors = remember(chat.skillCatalog, accent) { SkillCommandColors(chat.skillCatalog, accent) }
                BasicTextField(
                    value = shown,
                    onValueChange = {
                        field = it
                        chat.draft = it.text
                    },
                    visualTransformation = commandColors,
                    modifier = Modifier.weight(1f).padding(vertical = 7.dp),
                    textStyle = textStyle.copy(color = MaterialTheme.colorScheme.onSurface),
                    cursorBrush = SolidColor(MaterialTheme.colorScheme.primary),
                    maxLines = 8,
                    decorationBox = { field ->
                        Box {
                            if (chat.draft.isEmpty()) Text(placeholder, style = textStyle, color = CedarColors.secondaryText, maxLines = 1)
                            field()
                        }
                    },
                )
                if (chat.isActive) {
                    FilledIconButton(
                        onClick = { chat.stop() },
                        enabled = chat.pendingPrompt == null,
                        modifier = Modifier.size(36.dp),
                        shape = RoundedCornerShape(ChipRadius),
                        colors = IconButtonDefaults.filledIconButtonColors(
                            containerColor = MaterialTheme.colorScheme.onSurface,
                            contentColor = MaterialTheme.colorScheme.background,
                        ),
                    ) {
                        Icon(Icons.Filled.Stop, stringResource(R.string.stop), Modifier.size(18.dp))
                    }
                } else {
                    FilledIconButton(
                        onClick = { chat.send() },
                        enabled = chat.canSend,
                        modifier = Modifier.size(36.dp),
                        shape = RoundedCornerShape(ChipRadius),
                        colors = IconButtonDefaults.filledIconButtonColors(
                            containerColor = CedarColors.attentionFill,
                            contentColor = CedarColors.onAttentionFill,
                            disabledContainerColor = MaterialTheme.colorScheme.surfaceContainerHighest,
                            disabledContentColor = CedarColors.secondaryText,
                        ),
                    ) {
                        Icon(Icons.Filled.ArrowUpward, stringResource(R.string.send), Modifier.size(20.dp))
                    }
                }
            }
            // Only skill commands, nothing asked yet: say why Send waits.
            if (SlashCommands.onlyCommands(chat.draft, chat.skillCatalog)) {
                val names = SlashCommands.invoked(chat.draft, chat.skillCatalog).joinToString(" ") { "/$it" }
                Text(
                    stringResource(R.string.skill_needs_task, names),
                    style = MaterialTheme.typography.bodySmall,
                    color = CedarColors.secondaryText,
                    modifier = Modifier.padding(horizontal = 14.dp),
                )
            }
        }
    }
}

