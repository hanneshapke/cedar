package dev.cedar.cedar.ui

import androidx.compose.animation.animateColorAsState
import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.selection.selectableGroup
import androidx.compose.ui.draw.shadow
import androidx.compose.ui.semantics.Role
import androidx.compose.foundation.background
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.outlined.Chat
import androidx.compose.material.icons.outlined.Close
import androidx.compose.material.icons.outlined.Search
import androidx.compose.material.icons.outlined.Delete
import androidx.compose.material.icons.outlined.Edit
import androidx.compose.material.icons.outlined.OpenInBrowser
import androidx.compose.material.icons.outlined.SmartToy
import androidx.compose.material.icons.outlined.Settings
import androidx.compose.material.icons.outlined.StarBorder
import androidx.compose.material.icons.outlined.Star
import androidx.compose.material.icons.outlined.EditNote
import androidx.compose.material.icons.outlined.WifiOff
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.OutlinedTextFieldDefaults
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.CenterAlignedTopAppBar
import androidx.compose.material3.pulltorefresh.PullToRefreshBox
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
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.withStyle
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import dev.cedar.cedar.AppModel
import dev.cedar.cedar.R
import dev.cedar.cedar.SidebarMode
import dev.cedar.core.Conversation
import dev.cedar.core.searchRanges
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch

/** The list: a search field over Today | Chats | Starred | Agents, as iOS/Cedar/Features/Conversations/ConversationListView.swift. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun ConversationListScreen(app: AppModel) {
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    var actionError by remember { mutableStateOf<String?>(null) }
    var renaming by remember { mutableStateOf<Conversation?>(null) }

    fun act(block: suspend () -> Unit) {
        scope.launch {
            try {
                block()
            } catch (e: kotlinx.coroutines.CancellationException) {
                throw e
            } catch (e: Exception) {
                actionError = context.describe(e)
            }
        }
    }

    LaunchedEffect(app.sidebarMode) {
        when (app.sidebarMode) {
            SidebarMode.TODAY -> app.refreshTimeline()
            SidebarMode.CHATS -> {}
            // Stars set on the web or the desktop app since the last refresh.
            SidebarMode.STARRED -> app.refresh()
            SidebarMode.AGENTS -> app.refreshAgents()
        }
    }

    LaunchedEffect(app.searchQuery) {
        // A moment after the last keystroke; an emptied field clears the results at once.
        if (app.isSearching) delay(250)
        app.search()
    }
    // Back leaves the search before it leaves the app.
    androidx.activity.compose.BackHandler(enabled = app.searchText.isNotEmpty()) { app.searchText = "" }

    Scaffold(
        topBar = {
            CenterAlignedTopAppBar(
                // The wordmark stands in for the title.
                title = { CedarWordmark() },
                navigationIcon = {
                    IconButton(onClick = { app.showingSettings = true }) { Icon(Icons.Outlined.Settings, stringResource(R.string.settings)) }
                },
                actions = {
                    IconButton(
                        onClick = {
                            app.sidebarMode = SidebarMode.CHATS
                            app.newChat()
                        },
                        enabled = app.settings.isConfigured,
                    ) { Icon(Icons.Outlined.EditNote, stringResource(R.string.new_chat)) }
                },
            )
        },
    ) { padding ->
        Column(Modifier.padding(padding).fillMaxSize()) {
            SearchField(
                text = app.searchText,
                onChange = { app.searchText = it },
                modifier = Modifier.fillMaxWidth().padding(start = 16.dp, end = 16.dp, top = 2.dp, bottom = 8.dp),
            )
            // A search looks through all three lists, so the switch steps aside for it.
            if (!app.isSearching) {
                SegmentedSwitch(
                    options = listOf(
                        SidebarMode.TODAY to stringResource(R.string.tab_today),
                        SidebarMode.CHATS to stringResource(R.string.tab_chats),
                        SidebarMode.STARRED to stringResource(R.string.tab_starred),
                        SidebarMode.AGENTS to stringResource(R.string.tab_agents),
                    ),
                    selected = app.sidebarMode,
                    onSelect = { app.sidebarMode = it },
                    // How many agents' runs wait to be read, and how many things on Today need the person.
                    count = {
                        when (it) {
                            SidebarMode.AGENTS -> app.agentsUnread
                            SidebarMode.TODAY -> app.timeline?.needsYou ?: 0
                            else -> 0
                        }
                    },
                    modifier = Modifier.fillMaxWidth().padding(start = 16.dp, end = 16.dp, top = 4.dp, bottom = 10.dp),
                )
            }
            PullToRefreshBox(
                isRefreshing = app.isRefreshing,
                onRefresh = { scope.launch { app.refresh() } },
                modifier = Modifier.fillMaxSize(),
            ) {
                if (app.isSearching) {
                    SearchRows(app, onAction = ::act)
                } else {
                    when (app.sidebarMode) {
                        SidebarMode.TODAY -> TodayRows(app, onAction = ::act)
                        SidebarMode.CHATS -> ChatRows(app, onAction = ::act, onRename = { renaming = it })
                        SidebarMode.STARRED -> StarredRows(app, onAction = ::act)
                        SidebarMode.AGENTS -> AgentRows(app, onAction = ::act)
                    }
                }
            }
        }
    }

    renaming?.let { conversation ->
        RenameDialog(conversation.titleOr(stringResource(R.string.new_chat)), onDismiss = { renaming = null }) { title ->
            renaming = null
            if (title.isNotBlank()) act { app.rename(conversation, title.trim()) }
        }
    }
    ErrorDialog(stringResource(R.string.could_not_do_that), actionError) { actionError = null }
}

@Composable
private fun ChatRows(app: AppModel, onAction: (suspend () -> Unit) -> Unit, onRename: (Conversation) -> Unit) {
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    if (app.conversations.isEmpty() && !app.isRefreshing) {
        // In a scrollable column, so pulling to refresh still works on an empty list.
        LazyColumn(Modifier.fillMaxSize()) {
            item {
                val error = app.listError
                if (error != null) {
                    // Nothing to list and no server: say what went wrong and where to fix it.
                    EmptyState(Icons.Outlined.WifiOff, stringResource(R.string.no_server_title), error, Modifier.padding(top = 80.dp))
                    Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(8.dp, Alignment.CenterHorizontally)) {
                        Button(onClick = { app.showingSettings = true }) {
                            Icon(Icons.Outlined.Settings, null, Modifier.size(18.dp))
                            Spacer(Modifier.width(6.dp))
                            Text(stringResource(R.string.server_settings))
                        }
                        OutlinedButton(onClick = { scope.launch { app.refresh() } }) { Text(stringResource(R.string.try_again)) }
                    }
                } else {
                    EmptyState(
                        Icons.AutoMirrored.Outlined.Chat, stringResource(R.string.empty_chats_title), stringResource(R.string.empty_chats_text),
                        Modifier.padding(top = 80.dp),
                    )
                }
            }
        }
        return
    }
    LazyColumn(Modifier.fillMaxSize()) {
        // With nothing listed, the empty state above shows the error instead.
        app.listError?.let { error -> item { ErrorLine(error) } }
        items(app.conversations, key = { it.id }) { conversation ->
            val starred = app.isStarred(conversation.id)
            ConversationRow(
                conversation = conversation,
                selected = app.selection == conversation.id,
                running = app.isRunning(conversation.id),
                starred = starred,
                onClick = { app.selection = conversation.id },
                menu = listOf(
                    MenuAction(
                        stringResource(if (starred) R.string.unstar else R.string.star),
                        if (starred) Icons.Outlined.StarBorder else Icons.Outlined.Star,
                    ) {
                        onAction { app.setStarred(conversation.id, !starred) }
                    },
                    MenuAction(stringResource(R.string.rename), Icons.Outlined.Edit) { onRename(conversation) },
                    MenuAction(stringResource(R.string.open_on_web), Icons.Outlined.OpenInBrowser) {
                        app.client?.let { openUrl(context, it.webURL(conversation.id)) }
                    },
                    MenuAction(stringResource(R.string.delete), Icons.Outlined.Delete, destructive = true) {
                        onAction {
                            try {
                                app.delete(conversation)
                            } catch (e: Exception) {
                                app.refresh()
                                throw e
                            }
                        }
                    },
                ),
            )
        }
    }
}

/** Chats and agents' runs together, most recently starred first. */
@Composable
private fun StarredRows(app: AppModel, onAction: (suspend () -> Unit) -> Unit) {
    val context = LocalContext.current
    if (app.starred.isEmpty() && app.starredError == null) {
        LazyColumn(Modifier.fillMaxSize()) {
            item {
                if (app.starredLoaded) {
                    EmptyState(
                        Icons.Outlined.StarBorder, stringResource(R.string.empty_starred_title), stringResource(R.string.empty_starred_text),
                        Modifier.padding(top = 80.dp),
                    )
                } else {
                    Loading()
                }
            }
        }
        return
    }
    LazyColumn(Modifier.fillMaxSize()) {
        app.starredError?.let { error -> item { ErrorLine(error) } }
        items(app.starred, key = { it.id }) { conversation ->
            ConversationRow(
                conversation = conversation,
                selected = app.selection == conversation.id,
                running = app.isRunning(conversation.id),
                starred = false,
                onClick = { app.selection = conversation.id },
                menu = listOf(
                    MenuAction(stringResource(R.string.unstar), Icons.Outlined.StarBorder) { onAction { app.setStarred(conversation.id, false) } },
                    MenuAction(stringResource(R.string.open_on_web), Icons.Outlined.OpenInBrowser) {
                        app.client?.let { openUrl(context, it.webURL(conversation.id)) }
                    },
                ),
            )
        }
    }
}

/** The search field over the list: it looks through the titles and messages of every conversation. */
@Composable
private fun SearchField(text: String, onChange: (String) -> Unit, modifier: Modifier = Modifier) {
    val focus = LocalFocusManager.current
    OutlinedTextField(
        value = text,
        onValueChange = { onChange(it.take(200)) },
        modifier = modifier,
        singleLine = true,
        placeholder = { Text(stringResource(R.string.search_conversations), maxLines = 1, overflow = TextOverflow.Ellipsis) },
        leadingIcon = { Icon(Icons.Outlined.Search, null, Modifier.size(20.dp)) },
        trailingIcon = {
            if (text.isNotEmpty()) {
                IconButton(onClick = { onChange("") }) { Icon(Icons.Outlined.Close, stringResource(R.string.clear_search), Modifier.size(18.dp)) }
            }
        },
        keyboardOptions = KeyboardOptions(imeAction = ImeAction.Search),
        keyboardActions = KeyboardActions(onSearch = { focus.clearFocus() }),
        shape = RoundedCornerShape(50),
        colors = OutlinedTextFieldDefaults.colors(
            unfocusedBorderColor = androidx.compose.ui.graphics.Color.Transparent,
            unfocusedContainerColor = MaterialTheme.colorScheme.surfaceContainerHighest,
            focusedContainerColor = MaterialTheme.colorScheme.surfaceContainerHighest,
        ),
    )
}

/**
 * What a search found in the titles and messages: chats and scheduled runs together, most recently
 * active first, each with the passage that matched.
 */
@Composable
private fun SearchRows(app: AppModel, onAction: (suspend () -> Unit) -> Unit) {
    val context = LocalContext.current
    val results = app.searchResults
    // What else has the words, where the server searches everything: agents, memories, record sets.
    val found = app.searchFound
    if (results.isNullOrEmpty() && (found == null || found.isEmpty) && app.searchError == null) {
        LazyColumn(Modifier.fillMaxSize()) {
            item {
                if (results != null) {
                    EmptyState(
                        Icons.Outlined.Search, stringResource(R.string.search_empty_title), stringResource(R.string.search_empty_text, app.searchQuery),
                        Modifier.padding(top = 80.dp),
                    )
                } else {
                    Loading()
                }
            }
        }
        return
    }
    LazyColumn(Modifier.fillMaxSize()) {
        app.searchError?.let { error -> item { ErrorLine(error) } }
        items(results.orEmpty(), key = { it.id }) { conversation ->
            val starred = app.isStarred(conversation.id)
            ConversationRow(
                conversation = conversation,
                selected = app.selection == conversation.id,
                running = app.isRunning(conversation.id),
                starred = starred,
                onClick = { app.selection = conversation.id },
                menu = listOf(
                    MenuAction(
                        stringResource(if (starred) R.string.unstar else R.string.star),
                        if (starred) Icons.Outlined.StarBorder else Icons.Outlined.Star,
                    ) {
                        onAction { app.setStarred(conversation.id, !starred) }
                    },
                    MenuAction(stringResource(R.string.open_on_web), Icons.Outlined.OpenInBrowser) {
                        app.client?.let { openUrl(context, it.webURL(conversation.id)) }
                    },
                ),
                snippet = conversation.snippet,
                query = app.searchQuery,
            )
        }
        if (found != null) {
            if (found.agents.isNotEmpty()) {
                item(key = "found-agents") { FoundHeader(stringResource(R.string.tab_agents)) }
                items(found.agents, key = { "found-agent-${it.id}" }) { agent ->
                    FoundRow(agent.title, context.describe(agent.trigger)) { app.openAgent(agent.id) }
                }
            }
            if (found.memories.isNotEmpty()) {
                item(key = "found-memories") { FoundHeader(stringResource(R.string.memory)) }
                items(found.memories, key = { "found-memory-${it.id}" }) { memory ->
                    FoundRow(memory.text, null) { app.showingMemory = true }
                }
            }
            if (found.records.isNotEmpty()) {
                item(key = "found-records") { FoundHeader(stringResource(R.string.records)) }
                items(found.records, key = { "found-records-${it.name}" }) { set ->
                    FoundRow(set.name, set.description.takeIf { it.isNotBlank() }) { app.showingRecords = true }
                }
            }
        }
    }
}

/** What kind of thing the rows under it are, among a search's results. */
@Composable
private fun FoundHeader(title: String) {
    Text(
        title,
        style = MaterialTheme.typography.labelMedium,
        fontWeight = FontWeight.SemiBold,
        color = CedarColors.secondaryText,
        modifier = Modifier.padding(start = 24.dp, end = 16.dp, top = 14.dp, bottom = 4.dp),
    )
}

/** Something a search found that isn't a conversation: an agent, a memory, a record set. */
@Composable
private fun FoundRow(title: String, detail: String?, onClick: () -> Unit) {
    Column(
        Modifier.fillMaxWidth().clickable(onClick = onClick).padding(horizontal = 24.dp, vertical = 10.dp),
        verticalArrangement = Arrangement.spacedBy(2.dp),
    ) {
        Text(title, maxLines = 2, overflow = TextOverflow.Ellipsis)
        if (detail != null) {
            Text(detail, style = MaterialTheme.typography.bodySmall, color = CedarColors.secondaryText, maxLines = 1, overflow = TextOverflow.Ellipsis)
        }
    }
}

/** One entry of a row's long-press menu. */
data class MenuAction(
    val label: String,
    val icon: androidx.compose.ui.graphics.vector.ImageVector,
    val destructive: Boolean = false,
    val enabled: Boolean = true,
    val run: () -> Unit,
)

/** A row that opens on a tap and offers its actions on a long press. */
@OptIn(ExperimentalFoundationApi::class)
@Composable
fun MenuRow(
    selected: Boolean,
    onClick: (() -> Unit)?,
    menu: List<MenuAction>,
    modifier: Modifier = Modifier,
    content: @Composable () -> Unit,
) {
    var open by remember { mutableStateOf(false) }
    Box(modifier) {
        Box(
            Modifier
                .fillMaxWidth()
                .padding(horizontal = 8.dp)
                .clip(RoundedCornerShape(14.dp))
                .background(if (selected) MaterialTheme.colorScheme.primary.copy(alpha = 0.12f) else androidx.compose.ui.graphics.Color.Transparent)
                .combinedClickable(
                    onClick = { onClick?.invoke() ?: run { if (menu.isNotEmpty()) open = true } },
                    onLongClick = if (menu.isNotEmpty()) ({ open = true }) else null,
                ),
        ) { content() }
        DropdownMenu(expanded = open, onDismissRequest = { open = false }) {
            menu.forEach { action ->
                DropdownMenuItem(
                    text = { Text(action.label, color = if (action.destructive) CedarColors.error else androidx.compose.ui.graphics.Color.Unspecified) },
                    leadingIcon = { Icon(action.icon, null, tint = if (action.destructive) CedarColors.error else MaterialTheme.colorScheme.onSurfaceVariant) },
                    enabled = action.enabled,
                    onClick = {
                        open = false
                        action.run()
                    },
                )
            }
        }
    }
}

@Composable
private fun ConversationRow(
    conversation: Conversation,
    selected: Boolean,
    running: Boolean,
    /** Marks the row with a star (the Chats list; the Starred list needs none). */
    starred: Boolean,
    onClick: () -> Unit,
    menu: List<MenuAction>,
    /** The passage a search matched, shown under the row with the words of `query` marked. */
    snippet: String? = null,
    query: String = "",
) {
    MenuRow(selected, onClick, menu) {
        Row(Modifier.fillMaxWidth().padding(horizontal = 8.dp, vertical = 10.dp), verticalAlignment = Alignment.CenterVertically) {
            RowIcon(
                if (conversation.scheduleId != null) Icons.Outlined.SmartToy else Icons.AutoMirrored.Outlined.Chat,
                tint = if (conversation.needsAnswer) CedarColors.signal else MaterialTheme.colorScheme.primary,
                running = running,
            )
            Spacer(Modifier.width(12.dp))
            Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                val small = MaterialTheme.typography.bodySmall
                Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    Row(Modifier.weight(1f), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                        Text(
                            conversation.titleOr(stringResource(R.string.new_chat)),
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                            fontWeight = if (conversation.unread) FontWeight.SemiBold else FontWeight.Normal,
                            modifier = Modifier.weight(1f, fill = false),
                        )
                        if (starred) StarMark()
                    }
                    Text(
                        relative(conversation.updatedAt),
                        style = small,
                        fontWeight = if (conversation.unread) FontWeight.SemiBold else FontWeight.Normal,
                        color = if (conversation.unread) MaterialTheme.colorScheme.primary else CedarColors.secondaryText,
                        maxLines = 1,
                    )
                }
                Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                    Row(
                        Modifier.weight(1f),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(4.dp),
                    ) {
                        if (conversation.scheduleId != null) {
                            // An agent's run: say whose.
                            Icon(Icons.Outlined.SmartToy, null, Modifier.size(12.dp), tint = CedarColors.secondaryText)
                            Text(
                                conversation.scheduleTitle ?: stringResource(R.string.agent),
                                style = small, color = CedarColors.secondaryText, maxLines = 1, overflow = TextOverflow.Ellipsis,
                                modifier = Modifier.weight(1f, fill = false),
                            )
                        }
                        conversation.model?.takeIf { it.isNotEmpty() }?.let {
                            Text(
                                if (conversation.scheduleId != null) "· $it" else it,
                                style = small, color = CedarColors.secondaryText, maxLines = 1, overflow = TextOverflow.Ellipsis,
                                modifier = Modifier.weight(1f, fill = false),
                            )
                        }
                    }
                    if (conversation.needsAnswer) {
                        NeedsAnswerChip()
                    } else if (conversation.unread) {
                        UnreadDot(true, size = 9)
                    }
                }
                if (!snippet.isNullOrEmpty()) {
                    val found = SpanStyle(color = MaterialTheme.colorScheme.onSurface, fontWeight = FontWeight.SemiBold)
                    Text(
                        buildAnnotatedString {
                            var at = 0
                            for (range in searchRanges(snippet, query)) {
                                if (range.first < at) continue
                                append(snippet.substring(at, range.first))
                                withStyle(found) { append(snippet.substring(range)) }
                                at = range.last + 1
                            }
                            append(snippet.substring(at))
                        },
                        style = small, color = CedarColors.secondaryText, maxLines = 2, overflow = TextOverflow.Ellipsis,
                    )
                }
            }
        }
    }
}

@Composable
fun UnreadDot(visible: Boolean, modifier: Modifier = Modifier, size: Int = 8) {
    Box(
        modifier
            .size(size.dp)
            .clip(CircleShape)
            .background(if (visible) MaterialTheme.colorScheme.primary else androidx.compose.ui.graphics.Color.Transparent),
    )
}

@Composable
fun NeedsAnswerChip() {
    Text(
        stringResource(R.string.needs_answer),
        style = MaterialTheme.typography.labelSmall,
        fontWeight = FontWeight.SemiBold,
        color = CedarColors.signal,
        modifier = Modifier
            .clip(RoundedCornerShape(50))
            .background(MaterialTheme.colorScheme.secondaryContainer)
            .padding(horizontal = 8.dp, vertical = 3.dp),
    )
}

@Composable
private fun RenameDialog(initial: String, onDismiss: () -> Unit, onSave: (String) -> Unit) {
    var title by remember { mutableStateOf(initial) }
    AlertDialog(
        onDismissRequest = onDismiss,
        title = { Text(stringResource(R.string.rename_conversation)) },
        text = { OutlinedTextField(title, { title = it }, singleLine = true, label = { Text(stringResource(R.string.title)) }) },
        confirmButton = { TextButton(onClick = { onSave(title) }) { Text(stringResource(R.string.save)) } },
        dismissButton = { TextButton(onClick = onDismiss) { Text(stringResource(R.string.cancel)) } },
    )
}

/** A switch between a few choices (the list's Chats | Starred | Agents): a pill with the picked one raised, and a count where there is one. */
@Composable
fun <T> SegmentedSwitch(
    options: List<Pair<T, String>>,
    selected: T,
    onSelect: (T) -> Unit,
    modifier: Modifier = Modifier,
    count: (T) -> Int = { 0 },
) {
    Row(
        modifier
            .clip(RoundedCornerShape(50))
            .background(MaterialTheme.colorScheme.surfaceContainerHighest)
            .padding(3.dp)
            .selectableGroup(),
        horizontalArrangement = Arrangement.spacedBy(2.dp),
    ) {
        options.forEach { (value, label) ->
            val picked = selected == value
            val fill by animateColorAsState(
                if (picked) MaterialTheme.colorScheme.surfaceContainer else androidx.compose.ui.graphics.Color.Transparent,
                label = "segment",
            )
            Row(
                Modifier
                    .weight(1f)
                    .then(if (picked) Modifier.shadow(2.dp, RoundedCornerShape(50)) else Modifier)
                    .clip(RoundedCornerShape(50))
                    .background(fill)
                    .selectable(selected = picked, role = Role.Tab, onClick = { onSelect(value) })
                    .padding(vertical = 8.dp),
                horizontalArrangement = Arrangement.Center,
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Text(
                    label,
                    style = MaterialTheme.typography.labelLarge,
                    fontWeight = if (picked) FontWeight.SemiBold else FontWeight.Medium,
                    color = if (picked) MaterialTheme.colorScheme.onSurface else CedarColors.secondaryText,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
                val waiting = count(value)
                if (waiting > 0) {
                    Spacer(Modifier.width(5.dp))
                    Text(
                        "$waiting",
                        style = MaterialTheme.typography.labelSmall,
                        fontWeight = FontWeight.Bold,
                        color = CedarColors.onAttentionFill,
                        modifier = Modifier
                            .clip(RoundedCornerShape(50))
                            .background(CedarColors.attentionFill)
                            .padding(horizontal = 6.dp, vertical = 1.dp),
                    )
                }
            }
        }
    }
}
