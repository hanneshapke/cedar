package dev.cedar.cedar.ui

import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material.icons.outlined.CloudUpload
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Scaffold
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
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import dev.cedar.cedar.AppModel
import dev.cedar.cedar.R
import dev.cedar.core.EgressCall
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.launch

/**
 * Settings → External Requests: what was sent to outside APIs for the user, newest first, as the
 * web chat's table lists it: the tool that sent it (if one did), the API, the request, the
 * response and when. A row's button switches its tool off for the user's conversations and
 * agents, or back on; a tap opens the request and the response in full. Clear in the top bar
 * forgets the list. A switch applies at once, like the language: from the next message on.
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun ExternalRequestsScreen(app: AppModel) {
    val scope = rememberCoroutineScope()
    var confirmClear by remember { mutableStateOf(false) }
    var actionError by remember { mutableStateOf<String?>(null) }
    var openId by remember { mutableStateOf<String?>(null) }
    var loadingMore by remember { mutableStateOf(false) }

    fun act(block: suspend () -> Unit) {
        scope.launch {
            try {
                block()
            } catch (e: CancellationException) {
                throw e
            } catch (e: Exception) {
                actionError = app.describe(e)
            }
        }
    }

    LaunchedEffect(Unit) { app.refreshEgress() }

    Scaffold(
        topBar = {
            TopAppBar(
                title = { Text(stringResource(R.string.egress)) },
                navigationIcon = {
                    IconButton(onClick = { app.showingEgress = false }) {
                        Icon(Icons.AutoMirrored.Filled.ArrowBack, stringResource(R.string.back))
                    }
                },
                actions = {
                    if (app.egressCalls.isNotEmpty()) {
                        TextButton(onClick = { confirmClear = true }) { Text(stringResource(R.string.egress_clear), color = CedarColors.error) }
                    }
                },
            )
        },
    ) { padding ->
        Box(Modifier.padding(padding).fillMaxSize(), contentAlignment = Alignment.TopCenter) {
            LazyColumn(Modifier.widthIn(max = 640.dp).fillMaxSize()) {
                app.egressError?.let { error -> item { ErrorLine(error) } }
                if (app.egressLoaded && !app.egressRecording) {
                    item { ErrorLine(stringResource(R.string.egress_not_recording)) }
                } else if (app.egressLoaded && !app.egressSupported) {
                    item { ErrorLine(stringResource(R.string.egress_old_server)) }
                }
                when {
                    !app.egressLoaded -> if (app.egressError == null) item { Loading() }
                    app.egressCalls.isEmpty() -> item {
                        EmptyState(
                            Icons.Outlined.CloudUpload, stringResource(R.string.egress_empty_title), stringResource(R.string.egress_empty_text),
                            Modifier.padding(top = 80.dp),
                        )
                    }
                    else -> {
                        items(app.egressCalls, key = { it.id }) { call ->
                            EgressRow(call, onOpen = { openId = call.id }) { off -> act { app.setToolOff(call.tool.orEmpty(), off) } }
                            HorizontalDivider()
                        }
                        if (app.egressNextBefore != null) {
                            item {
                                Box(Modifier.fillMaxWidth().padding(12.dp), contentAlignment = Alignment.Center) {
                                    TextButton(
                                        enabled = !loadingMore,
                                        onClick = {
                                            loadingMore = true
                                            scope.launch {
                                                try {
                                                    app.refreshEgress(more = true)
                                                } finally {
                                                    loadingMore = false
                                                }
                                            }
                                        },
                                    ) { Text(stringResource(R.string.egress_more)) }
                                }
                            }
                        }
                    }
                }
                if (app.egressLoaded) {
                    item {
                        Text(
                            plural(R.plurals.egress_footnote, app.egressKeepDays, app.egressKeepDays),
                            style = MaterialTheme.typography.bodySmall,
                            color = CedarColors.secondaryText,
                            modifier = Modifier.padding(16.dp),
                        )
                    }
                }
            }
        }
    }

    // Looked up each time, so the dialog's button follows the switch.
    app.egressCalls.firstOrNull { it.id == openId }?.let { call ->
        EgressDetail(call, onDismiss = { openId = null }) { off -> act { app.setToolOff(call.tool.orEmpty(), off) } }
    }

    if (confirmClear) {
        AlertDialog(
            onDismissRequest = { confirmClear = false },
            title = { Text(stringResource(R.string.egress_clear_title)) },
            text = { Text(stringResource(R.string.egress_clear_text)) },
            confirmButton = {
                TextButton(onClick = {
                    confirmClear = false
                    act { app.clearEgress() }
                }) { Text(stringResource(R.string.egress_clear), color = CedarColors.error) }
            },
            dismissButton = { TextButton(onClick = { confirmClear = false }) { Text(stringResource(R.string.cancel)) } },
        )
    }
    ErrorDialog(stringResource(R.string.could_not_do_that), actionError) { actionError = null }
}

/** What came back, in a word: the status code, "Failed" when nothing did, or "Sent" when cedar doesn't see the answer. */
@Composable
private fun outcome(call: EgressCall): String = when {
    call.error != null -> stringResource(R.string.egress_failed)
    call.status != null -> call.status.toString()
    else -> stringResource(R.string.egress_sent)
}

/**
 * One request: the tool (or that none sent it), the API and its host, the request's first line,
 * how it ended and when; and for a tool's request the button that switches the tool. A tap opens it.
 */
@Composable
private fun EgressRow(call: EgressCall, onOpen: () -> Unit, onSwitch: (Boolean) -> Unit) {
    Column(
        Modifier.fillMaxWidth().clickable(onClick = onOpen).padding(horizontal = 16.dp, vertical = 10.dp),
        verticalArrangement = Arrangement.spacedBy(3.dp),
    ) {
        Row(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalAlignment = Alignment.CenterVertically) {
            Text(
                call.tool ?: stringResource(R.string.egress_no_tool),
                fontFamily = if (call.tool != null) FontFamily.Monospace else FontFamily.Default,
                fontWeight = FontWeight.SemiBold,
                color = if (call.tool != null) MaterialTheme.colorScheme.onSurface else CedarColors.secondaryText,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
                modifier = Modifier.weight(1f),
            )
            Text(
                outcome(call),
                style = MaterialTheme.typography.labelMedium,
                color = if (call.error != null || (call.status ?: 200) >= 400) CedarColors.error else CedarColors.secondaryText,
            )
        }
        Text("${call.api} · ${call.host}", style = MaterialTheme.typography.bodyMedium, maxLines = 1, overflow = TextOverflow.Ellipsis)
        Text(
            "${call.method} ${call.url}",
            style = MaterialTheme.typography.bodySmall,
            fontFamily = FontFamily.Monospace,
            color = CedarColors.secondaryText,
            maxLines = 2,
            overflow = TextOverflow.Ellipsis,
        )
        Row(verticalAlignment = Alignment.CenterVertically) {
            Text(
                shortDateTime(call.startedAt),
                style = MaterialTheme.typography.bodySmall,
                color = CedarColors.secondaryText,
                modifier = Modifier.weight(1f),
            )
            if (call.tool != null) SwitchButton(call, onSwitch)
        }
    }
}

/** "Turn Off" for a tool that is on, "Turn Back On" for one that is off. */
@Composable
private fun SwitchButton(call: EgressCall, onSwitch: (Boolean) -> Unit) {
    if (call.toolOff) {
        OutlinedButton(onClick = { onSwitch(false) }) { Text(stringResource(R.string.egress_turn_on)) }
    } else {
        OutlinedButton(onClick = { onSwitch(true) }) { Text(stringResource(R.string.egress_turn_off), color = CedarColors.error) }
    }
}

/** Everything about one request: every column of the web chat's table, with the request and the response as far as they were kept. */
@Composable
private fun EgressDetail(call: EgressCall, onDismiss: () -> Unit, onSwitch: (Boolean) -> Unit) {
    AlertDialog(
        onDismissRequest = onDismiss,
        title = { Text(call.api) },
        text = {
            SelectionContainer {
                Column(Modifier.verticalScroll(rememberScrollState()), verticalArrangement = Arrangement.spacedBy(10.dp)) {
                    Field(stringResource(R.string.egress_col_tool), call.tool ?: stringResource(R.string.egress_no_tool), mono = call.tool != null)
                    if (call.tool != null && call.toolOff) {
                        Text(stringResource(R.string.egress_tool_is_off), style = MaterialTheme.typography.bodySmall, color = CedarColors.error)
                    }
                    Field(stringResource(R.string.egress_col_api), "${call.api}\n${call.host}")
                    Field(
                        stringResource(R.string.egress_col_request),
                        listOfNotNull("${call.method} ${call.url}", call.request?.takeIf { it.isNotEmpty() }).joinToString("\n\n"),
                        mono = true,
                    )
                    Field(
                        stringResource(R.string.egress_col_response),
                        listOfNotNull(outcome(call), call.error, call.response?.takeIf { it.isNotEmpty() }).joinToString("\n\n"),
                        mono = true,
                    )
                    Field(stringResource(R.string.egress_col_when), shortDateTime(call.startedAt))
                }
            }
        },
        confirmButton = { TextButton(onClick = onDismiss) { Text(stringResource(R.string.ok)) } },
        dismissButton = {
            if (call.tool != null) {
                if (call.toolOff) {
                    TextButton(onClick = { onSwitch(false) }) { Text(stringResource(R.string.egress_turn_on)) }
                } else {
                    TextButton(onClick = { onSwitch(true) }) { Text(stringResource(R.string.egress_turn_off), color = CedarColors.error) }
                }
            }
        },
    )
}

@Composable
private fun Field(label: String, value: String, mono: Boolean = false) {
    Column(verticalArrangement = Arrangement.spacedBy(2.dp)) {
        Text(label, style = MaterialTheme.typography.labelSmall, color = CedarColors.secondaryText)
        Text(value, style = MaterialTheme.typography.bodySmall, fontFamily = if (mono) FontFamily.Monospace else FontFamily.Default)
    }
}
