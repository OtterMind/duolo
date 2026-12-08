package io.duolo.app

import io.duolo.app.core.AppError
import io.duolo.app.core.PairingLink
import android.Manifest
import android.content.Intent
import android.content.pm.PackageManager
import android.os.Build
import android.os.Bundle
import androidx.activity.result.contract.ActivityResultContracts
import androidx.core.content.ContextCompat
import androidx.activity.ComponentActivity
import androidx.activity.SystemBarStyle
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.animation.slideInVertically
import androidx.compose.animation.slideOutVertically
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.SheetState
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.lifecycle.lifecycleScope
import androidx.navigation.NavType
import androidx.navigation.compose.NavHost
import androidx.navigation.compose.composable
import androidx.navigation.compose.rememberNavController
import androidx.navigation.navArgument
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch

class MainActivity : ComponentActivity() {
    private val model get() = (application as DuoloApplication).model

    /** 调试时直接打开的界面，见 [handle]。 */
    private var debugRoute by mutableStateOf<String?>(null)

    /** Android 13 起发通知要用户允许。 */
    private val askNotifications = registerForActivityResult(ActivityResultContracts.RequestPermission()) {}

    /** 配好对、这个构建能收推送时，问一次能不能发通知（拒绝了不再问，系统设置里可以改）。 */
    private fun requestNotifications() {
        if (Build.VERSION.SDK_INT < 33 || !Push.configured) return
        if (ContextCompat.checkSelfPermission(this, Manifest.permission.POST_NOTIFICATIONS) == PackageManager.PERMISSION_GRANTED) return
        val prefs = getSharedPreferences("settings", MODE_PRIVATE)
        if (prefs.getBoolean("askedNotifications", false)) return
        prefs.edit().putBoolean("askedNotifications", true).apply()
        askNotifications.launch(Manifest.permission.POST_NOTIFICATIONS)
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        model.systemLocaleChanged()
        if (savedInstanceState == null) handle(intent)
        setContent {
            val dark = when (model.appearance) {
                "light" -> false
                "dark" -> true
                else -> isSystemInDarkTheme()
            }
            LaunchedEffect(dark) {
                val transparent = android.graphics.Color.TRANSPARENT
                val style = if (dark) SystemBarStyle.dark(transparent) else SystemBarStyle.light(transparent, transparent)
                enableEdgeToEdge(style, style)
            }
            LaunchedEffect(model.computers.isNotEmpty()) { if (model.computers.isNotEmpty()) requestNotifications() }
            CompositionLocalProvider(LocalModel provides model) { DuoloTheme(model.appearance, model.themeColors) { Root(debugRoute) } }
        }
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        handle(intent)
    }

    private fun handle(intent: Intent) {
        // 链接可能来自别的应用：先问用户，不能直接连。
        intent.data?.takeIf { it.scheme == "duolo" }?.let { model.handlePairing(it.toString()) }
        // 点了通知：打开那个任务。
        intent.getStringExtra(Push.EXTRA_COMPUTER)?.let { computer ->
            val plan = intent.getLongExtra(Push.EXTRA_PLAN, 0).takeIf { it > 0 }
            model.openNotification(computer, intent.getLongExtra(Push.EXTRA_TASK, 0), plan)
        }
        if (BuildConfig.DEBUG) {
            // For automated checks: -e duoloPair <link> pairs, -e duoloRoute task/1 opens a page (review/1 a task's review).
            intent.getStringExtra("duoloPair")?.let(PairingLink::parse)?.let { link ->
                if (model.computers.isEmpty()) lifecycleScope.launch { runCatching { model.pair(link) }.onFailure { model.problem = it as? AppError } }
            }
            debugRoute = intent.getStringExtra("duoloRoute")
        }
    }
}

@Composable
private fun Root(debugRoute: String?) {
    val model = LocalModel.current
    Box(Modifier.fillMaxSize().background(palette.bg)) {
        if (model.computers.isEmpty()) PairScreen() else MainScreens(debugRoute)
        VoiceOverlay()
        ProblemBanner()
        model.pendingPairing?.let { PairConfirm(it) }
    }
}

@Composable
private fun MainScreens(debugRoute: String?) {
    val model = LocalModel.current
    val nav = rememberNavController()
    /** 说完先改再发的话，带到新任务页。 */
    var draft by remember { mutableStateOf("") }
    var tab by rememberSaveable { mutableStateOf(HomeTab.Bot) }
    LaunchedEffect(model.notificationTask) {
        val id = model.notificationTask ?: return@LaunchedEffect
        model.notificationTask = null
        // Duolo Bot's chat is the first tab of the home screen.
        if (id == model.overview?.bot && model.overview?.dispatchDisabled == false) {
            tab = HomeTab.Bot
            nav.popBackStack("home", false)
            return@LaunchedEffect
        }
        // 只看别的项目时回到全部。
        model.rows.firstOrNull { it.task.id == id }?.let { row -> model.currentProject?.let { if (it.id != row.task.project) model.choose(null) } }
        nav.navigate("task/$id") { launchSingleTop = true }
    }
    // A fork from the open task: open the new one on top, so back returns to the first.
    LaunchedEffect(model.forkedTask) {
        val id = model.forkedTask ?: return@LaunchedEffect
        model.forkedTask = null
        nav.navigate("task/$id")
    }
    LaunchedEffect(debugRoute, model.rows.isEmpty()) {
        if (debugRoute == null || model.rows.isEmpty()) return@LaunchedEffect
        when (debugRoute) {
            "list" -> tab = HomeTab.Tasks
            "settings" -> tab = HomeTab.Settings
            else -> debugRoute.removePrefix("review/").toLongOrNull()?.let(model::openReview)
                ?: nav.navigate(debugRoute) { launchSingleTop = true }
        }
    }
    val newTask = {
        draft = ""
        nav.navigate("new")
    }
    NavHost(nav, startDestination = "home") {
        composable("home") {
            HomeScreen(
                tab, { tab = it },
                open = { if (it == model.overview?.bot) tab = HomeTab.Bot else nav.navigate("task/$it") },
                newTask = newTask,
                openLocalhost = { nav.navigate("localhost?url=${android.net.Uri.encode(it.url)}") },
                addComputer = { nav.navigate("pair") },
                automations = { nav.navigate("automations") },
                accounts = { nav.navigate("accounts") },
            )
        }
        composable("automations") {
            AutomationsScreen(close = { nav.popBackStack("home", false) }, open = { id ->
                // 只看别的项目时回到全部。
                model.rows.firstOrNull { it.task.id == id }?.let { row -> model.currentProject?.let { if (it.id != row.task.project) model.choose(null) } }
                nav.navigate("task/$id")
            })
        }
        composable("task/{id}", listOf(navArgument("id") { type = NavType.LongType })) { entry ->
            val id = entry.arguments!!.getLong("id")
            TaskScreen(
                id, back = { nav.popBackStack() },
                openLocalhost = { nav.navigate("localhost?url=${android.net.Uri.encode(it.url)}") },
                openAccounts = {
                    // Opened at the account the task's writer uses.
                    val task = model.overview?.tasks?.firstOrNull { it.id == id }
                    val agent = android.net.Uri.encode(task?.writer?.kind.orEmpty())
                    val account = android.net.Uri.encode(task?.account.orEmpty())
                    nav.navigate("accounts?agent=$agent&account=$account") { launchSingleTop = true }
                },
                openChanges = { nav.navigate("changes/$id") { launchSingleTop = true } },
            )
        }
        composable(
            "changes/{id}?path={path}",
            listOf(navArgument("id") { type = NavType.LongType }, navArgument("path") { type = NavType.StringType; defaultValue = "" }),
        ) { entry ->
            val args = entry.arguments!!
            ChangesScreen(args.getLong("id"), args.getString("path")?.ifEmpty { null }, close = { nav.popBackStack() })
        }
        composable("localhost?url={url}", listOf(navArgument("url") { type = NavType.StringType })) { entry ->
            val target = entry.arguments?.getString("url")?.let(io.duolo.app.core.LocalhostTarget::link)
            if (target == null) LaunchedEffect(Unit) { nav.popBackStack() } else LocalhostScreen(target, close = { nav.popBackStack() })
        }
        composable("new") { NewTaskScreen(draft, close = { nav.popBackStack() }) }
        composable("pair") {
            val before = remember { model.current?.deviceId }
            PairScreen(cancel = { nav.popBackStack("home", false) })
            LaunchedEffect(model.current?.deviceId) { if (model.current?.deviceId != before) nav.popBackStack("home", false) }
        }
        composable(
            "accounts?agent={agent}&account={account}",
            listOf(
                navArgument("agent") { type = NavType.StringType; defaultValue = "" },
                navArgument("account") { type = NavType.StringType; defaultValue = "" },
            ),
        ) { entry ->
            val args = entry.arguments
            AccountsScreen(
                agent = args?.getString("agent")?.ifEmpty { null },
                account = args?.getString("account")?.ifEmpty { null },
                close = { nav.popBackStack() },
            )
        }
    }
}

/** 出错时在顶部显示几秒。 */
@Composable
private fun ProblemBanner() {
    Box(Modifier.fillMaxSize().statusBarsPadding(), Alignment.TopCenter) { ProblemNotice() }
}

/** The error message itself, also on top of a bottom sheet ([DuoloSheet]): the app's own banner is underneath it. */
@Composable
fun ProblemNotice(modifier: Modifier = Modifier) {
    val model = LocalModel.current
    var shown by remember { mutableStateOf<AppError?>(null) }
    val problem = model.problem
    LaunchedEffect(problem) {
        if (problem != null) {
            shown = problem
            delay(5_000)
            model.problem = null
        }
    }
    AnimatedVisibility(problem != null, modifier, enter = slideInVertically { -it } + fadeIn(), exit = slideOutVertically { -it } + fadeOut()) {
        val shape = RoundedCornerShape(16.dp)
        Label(
            shown?.let(model::message).orEmpty(),
            Modifier.padding(16.dp).fillMaxWidth().clip(shape).background(palette.raised).border(1.dp, palette.line, shape)
                .clickable { model.problem = null }.padding(horizontal = 16.dp, vertical = 12.dp).semantics { liveRegion = LiveRegionMode.Polite },
            size = 14.sp,
        )
    }
}

/** A bottom sheet that shows errors on top of itself, so a failure in it doesn't look like nothing happened. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun DuoloSheet(
    onDismissRequest: () -> Unit,
    sheetState: SheetState = rememberModalBottomSheetState(),
    containerColor: Color = palette.bg,
    contentColor: Color = palette.text,
    content: @Composable ColumnScope.() -> Unit,
) {
    ModalBottomSheet(onDismissRequest, sheetState = sheetState, containerColor = containerColor, contentColor = contentColor) {
        Box {
            Column(content = content)
            ProblemNotice(Modifier.align(Alignment.TopCenter))
        }
    }
}
