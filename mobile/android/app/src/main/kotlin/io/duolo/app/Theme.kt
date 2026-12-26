package io.duolo.app

import io.duolo.app.core.AgentOption
import io.duolo.app.core.Localizer
import io.duolo.app.core.TaskRow
import android.icu.text.DisplayContext
import android.icu.text.MeasureFormat
import android.icu.text.RelativeDateTimeFormatter
import android.icu.util.Measure
import android.icu.util.MeasureUnit
import android.icu.util.ULocale
import android.provider.Settings
import androidx.compose.animation.core.LinearEasing
import androidx.compose.animation.core.animateFloat
import androidx.compose.animation.core.infiniteRepeatable
import androidx.compose.animation.core.rememberInfiniteTransition
import androidx.compose.animation.core.tween
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.defaultMinSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.selection.LocalTextSelectionColors
import androidx.compose.foundation.text.selection.TextSelectionColors
import androidx.compose.material3.LocalContentColor
import androidx.compose.material3.LocalTextStyle
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.darkColorScheme
import androidx.compose.material3.lightColorScheme
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.Immutable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.clip
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.ColorFilter
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.graphics.drawscope.scale
import androidx.compose.ui.graphics.drawscope.translate
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.ExperimentalTextApi
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.Font
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontVariation
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.TextUnit
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp

/** Phone colors depend only on the local appearance, including when paired with older desktops. */
@Immutable
data class Palette(
    val dark: Boolean,
    val bg: Color, val raised: Color, val bubble: Color, val button: Color, val text: Color, val muted: Color, val dim: Color, val line: Color,
    /** 绿色按钮上的字。 */
    val onGreen: Color,
    /** 写成文字的绿：浅色主题用深一档，不然看不清。 */
    val greenText: Color,
    val greenSoft: Color,
    /** 状态色，参照 GitHub（Primer）：浅色主题暗一档、深色主题亮一档；状态图标和状态文字用同一组，和电脑一致。 */
    val wait: Color, val bad: Color, val write: Color, val review: Color, val gray: Color,
    val green: Color = Color(0xFF07C160),
    /** The tab bar's icons not shown: brighter than [dim] in the dark, over the glass (docs/design/mobile-tabbar). */
    val tabIcon: Color = gray,
) {
    companion object {
        val Light = Palette(
            dark = false,
            bg = Color(0xFFFFFFFF), raised = Color(0xFFF3F5F7), bubble = Color(0xFFEEF1F4), button = Color(0xFFE1E5EA), text = Color(0xFF1C2127),
            muted = Color(0xFF57606E), dim = Color(0xFF66707E), line = Color(0xFFE7EAEE), onGreen = Color(0xFF04210F), greenText = Color(0xFF007A3A),
            greenSoft = Color(0xFFE6F8EF), wait = Color(0xFF9A6700), bad = Color(0xFFD1242F), write = Color(0xFF0969DA), review = Color(0xFF8250DF),
            gray = Color(0xFF59636E),
        )
        val Dark = Palette(
            dark = true,
            bg = Color(0xFF161616), raised = Color(0xFF222222), bubble = Color(0xFF262626), button = Color(0xFF2E2E2E), text = Color(0xFFE4E4E4),
            muted = Color(0xFFA3A3A3), dim = Color(0xFF8C8C8C), line = Color(0xFF2A2A2A), onGreen = Color(0xFF04210F), greenText = Color(0xFF07C160),
            greenSoft = Color(0xFF14301F), wait = Color(0xFFD29922), bad = Color(0xFFF85149), write = Color(0xFF4493F8), review = Color(0xFFAB7DF8),
            gray = Color(0xFF9198A1), tabIcon = Color(0xFFD1D7E0),
        )
    }
}

private val LocalPalette = staticCompositionLocalOf { Palette.Light }
val LocalModel = staticCompositionLocalOf<AppModel> { error("no model") }

val palette: Palette @Composable get() = LocalPalette.current

@OptIn(ExperimentalTextApi::class)
private fun mona(weight: Int) = Font(R.font.mona_sans, FontWeight(weight), variationSettings = FontVariation.Settings(FontVariation.weight(weight)))

/** Mona Sans；没有的字（中日韩等）系统自动换成自己的字体。 */
val MonaSans = FontFamily(mona(400), mona(500), mona(600))

@Composable
fun DuoloTheme(dark: Boolean, content: @Composable () -> Unit) {
    val p = if (dark) Palette.Dark else Palette.Light
    // Material 的弹窗、菜单也用同一套颜色。
    val scheme = (if (dark) darkColorScheme() else lightColorScheme()).copy(
        primary = p.greenText, onPrimary = p.onGreen, background = p.bg, onBackground = p.text, surface = p.bg, onSurface = p.text,
        onSurfaceVariant = p.muted, surfaceContainer = p.raised, surfaceContainerHigh = p.raised, surfaceContainerLow = p.bg, outline = p.line,
        outlineVariant = p.line, error = p.bad, secondaryContainer = p.greenSoft, onSecondaryContainer = p.greenText,
    )
    MaterialTheme(colorScheme = scheme) {
        CompositionLocalProvider(
            LocalPalette provides p,
            LocalContentColor provides p.text,
            LocalTextStyle provides TextStyle(fontFamily = MonaSans, fontSize = 16.sp, lineHeight = 24.sp, color = p.text),
            LocalTextSelectionColors provides TextSelectionColors(p.greenText, p.green.copy(alpha = 0.3f)),
            content = content,
        )
    }
}

/** 一段文字。 */
@Composable
fun Label(
    text: String,
    modifier: Modifier = Modifier,
    size: TextUnit = 16.sp,
    weight: FontWeight = FontWeight.Normal,
    color: Color = palette.text,
    maxLines: Int = Int.MAX_VALUE,
    align: TextAlign? = null,
    style: TextStyle = LocalTextStyle.current,
) = Text(
    text, modifier, color = color, fontSize = size, fontWeight = weight, lineHeight = size * 1.5f, maxLines = maxLines,
    overflow = androidx.compose.ui.text.style.TextOverflow.Ellipsis, textAlign = align, style = style,
)

/** GitHub Octicons, in [tint]; `tint = null` keeps a logo's own colors (Google's "G"). */
@Composable
fun Icon(id: Int, modifier: Modifier = Modifier, size: Dp = 18.dp, tint: Color? = palette.text) =
    Image(painterResource(id), null, modifier.size(size), colorFilter = tint?.let { ColorFilter.tint(it) })

/** 图标按钮：点按区 48×48，读屏时念 `label`。 */
@Composable
fun IconButton(id: Int, label: String, modifier: Modifier = Modifier, tint: Color = palette.text, enabled: Boolean = true, onClick: () -> Unit) = Box(
    modifier.size(48.dp).clip(CircleShape).clickable(enabled, role = Role.Button, onClick = onClick).semantics { contentDescription = label }
        .alpha(if (enabled) 1f else 0.4f),
    Alignment.Center,
) { Icon(id, tint = tint) }

@Composable
/** [small]: a size down, where several are stacked (signing in). */
fun BigButton(
    text: String, modifier: Modifier = Modifier, primary: Boolean = true, enabled: Boolean = true, small: Boolean = false, onClick: () -> Unit,
) = Box(
    // alpha() goes before the background: at 1f it adds no layer, and when a layer after the background goes away the
    // background may not be drawn again (Compose 1.9.2): the button vanished as the last question of a form was answered.
    modifier.fillMaxWidth().defaultMinSize(minHeight = if (small) 44.dp else 50.dp).alpha(if (enabled) 1f else 0.45f)
        .clip(RoundedCornerShape(if (small) 22.dp else 25.dp))
        .background(if (primary) palette.green else palette.button)
        .clickable(enabled, role = Role.Button, onClick = onClick)
        .padding(horizontal = 16.dp, vertical = if (small) 10.dp else 12.dp),
    Alignment.Center,
) {
    Label(text, size = if (small) 15.sp else 16.sp, weight = FontWeight.Medium, color = if (primary) palette.onGreen else palette.text, align = TextAlign.Center)
}

/** `#rrggbb`，读不出来时为空。 */
fun hexColor(hex: String?): Color? =
    hex?.takeIf { it.length == 7 && it.startsWith("#") }?.substring(1)?.toLongOrNull(16)?.let { Color(0xFF000000 or it) }

/** An agent's icon: the plugin's own (built in by mobile/scripts/gen-agent-icons.mjs), in the color the computer sends; for an
 *  agent added in the computer's Settings, the icon it sends ([io.duolo.app.core.AgentIcon]); without either, the initial. */
@Composable
fun AgentMark(agent: AgentOption, size: Dp = 14.dp) {
    val icon = agentIcons[agent.kind]
    val described = Modifier.semantics { contentDescription = agent.name }
    val color = hexColor(agent.color) ?: palette.muted
    val drawing = if (icon == null) LocalModel.current.drawing(agent) else null
    if (icon != null) {
        Icon(icon, described, size, color)
    } else if (drawing != null) {
        Canvas(described.size(size)) {
            val scale = minOf(this.size.width / drawing.width, this.size.height / drawing.height)
            translate((this.size.width - drawing.width * scale) / 2, (this.size.height - drawing.height * scale) / 2) {
                scale(scale, pivot = Offset.Zero) {
                    for (shape in drawing.shapes) {
                        val stroke = shape.stroke
                        if (stroke != null) drawPath(shape.path, color, style = Stroke(stroke, cap = shape.cap)) else drawPath(shape.path, color)
                    }
                }
            }
        }
    } else {
        Box(described.size(size).clip(RoundedCornerShape(3.dp)).background(palette.button), Alignment.Center) {
            Text(agent.kind.take(1).uppercase(), color = palette.muted, fontSize = (size.value * 0.7f).sp, fontWeight = FontWeight.SemiBold)
        }
    }
}

/** 列表里任务行左边的 Agent 图标：圆角方块，占名字和状态两行高。 */
/** 项目里的哪个仓库。 */
@Composable
fun RepoTag(name: String) = Label(
    name, Modifier.clip(RoundedCornerShape(5.dp)).background(palette.raised).padding(horizontal = 6.dp, vertical = 1.dp),
    size = 12.sp, color = palette.muted, maxLines = 1,
)

/** 任务状态的颜色、图标和名字，列表和详情都用这一份。 */
/** 状态图标的底色：两个主题一样，上面的白色图标都看得清；和电脑侧边栏同一组。 */
/** 状态图标的颜色，和状态文字同一组（[Palette]）；审阅通过用 GitHub 的绿，不用主题的微信绿。[ink] 是实心圆上的感叹号、数字。 */
@Immutable
data class StateFill(val wait: Color, val bad: Color, val write: Color, val review: Color, val pass: Color, val gray: Color, val faint: Color, val ink: Color) {
    companion object {
        val Light = Palette.Light.let {
            StateFill(it.wait, it.bad, it.write, it.review, pass = Color(0xFF1A7F37), gray = it.gray, faint = Color(0xFF818B98), ink = Color.White)
        }
        val Dark = Palette.Dark.let {
            StateFill(it.wait, it.bad, it.write, it.review, pass = Color(0xFF3FB950), gray = it.gray, faint = Color(0xFF656C76), ink = Color(0xFF0D1117))
        }
    }
}

val stateFill: StateFill @Composable get() = if (palette.dark) StateFill.Dark else StateFill.Light

/** [icon] 是上了色的 Octicon；审出问题时是圆里的问题数（[count]），等你确认是圆里的感叹号（[exclaim]），进行中是转的圈，这几种没有图标。[color] 是写成文字时的颜色。 */
data class StatusStyle(
    val icon: Int?,
    val count: Int?,
    val fill: Color,
    val color: Color,
    val label: String,
    val active: Boolean,
    val exclaim: Boolean = false,
)

@Composable
fun statusStyle(state: TaskRow.State, t: Localizer): StatusStyle {
    val p = palette
    val f = stateFill
    val count = (state as? TaskRow.State.Issues)?.count
    val (icon, fill, color) = when (state) {
        TaskRow.State.NeedsYou -> Triple(null, f.wait, p.wait)
        is TaskRow.State.Issues -> Triple(null, f.bad, p.bad)
        TaskRow.State.ReviewFailed -> Triple(R.drawable.ic_alert, f.bad, p.bad)
        TaskRow.State.Crashed -> Triple(R.drawable.ic_x_circle_fill, f.bad, p.bad)
        TaskRow.State.Writing -> Triple(null, f.write, p.write)
        TaskRow.State.Reviewing -> Triple(null, f.review, p.review)
        TaskRow.State.Passed -> Triple(R.drawable.ic_check_circle_fill, f.pass, p.greenText)
        TaskRow.State.Reviewed -> Triple(R.drawable.ic_eye, f.gray, p.gray)
        TaskRow.State.Written -> Triple(R.drawable.ic_check_circle, f.gray, p.gray)
        TaskRow.State.Ended -> Triple(R.drawable.ic_skip, f.gray, p.gray)
        TaskRow.State.NotStarted -> Triple(R.drawable.ic_issue_draft, f.faint, p.gray)
    }
    // 文案和电脑共用 state.*。
    val label = t("state.${state.code}", "count" to (count ?: 0))
    return StatusStyle(icon, count, fill, color, label, state.group == TaskRow.Group.Active, state == TaskRow.State.NeedsYou)
}

/**
 * 状态图标，参照 GitHub：颜色在图标上，不加底；只有等你确认（感叹号）和审出问题（数字）是实心圆。
 * 进行中只有一个圈，一段弧线在转（系统关了动画就不转）。读屏念状态名。
 */
/**
 * A faint circle with a quarter arc turning on it: a task that is writing or reviewing (the badges in the list, the avatars
 * on the home screen). Stands still when animations are turned off.
 */
@Composable
fun StatusRing(color: Color, width: Dp, modifier: Modifier = Modifier) {
    val still = LocalContext.current.let { Settings.Global.getFloat(it.contentResolver, Settings.Global.ANIMATOR_DURATION_SCALE, 1f) == 0f }
    val turn = if (!still) {
        val angle by rememberInfiniteTransition(label = "turn").animateFloat(0f, 360f, infiniteRepeatable(tween(1600, easing = LinearEasing)), "angle")
        angle
    } else {
        0f
    }
    Canvas(modifier) {
        val w = width.toPx()
        val r = this.size.minDimension / 2 - w / 2
        drawCircle(color.copy(alpha = 0.3f), r, style = Stroke(w))
        drawArc(color, turn - 90f, 90f, false, Offset(w / 2, w / 2), Size(r * 2, r * 2), style = Stroke(w, cap = StrokeCap.Round))
    }
}

@Composable
fun StatusBadge(style: StatusStyle, size: Dp = 32.dp) {
    val ink = stateFill.ink
    Box(Modifier.size(size).semantics { contentDescription = style.label }, Alignment.Center) {
        if (style.active) StatusRing(style.fill, size / 10, Modifier.matchParentSize())
        Canvas(Modifier.matchParentSize()) {
            val d = this.size.minDimension
            if (style.exclaim || style.count != null) {
                drawCircle(style.fill)
                if (style.exclaim) {
                    // 感叹号：一竖加一点，自己画，粗细跟着大小走。
                    val w = d * 0.12f
                    drawLine(ink, Offset(d / 2, d * 0.26f), Offset(d / 2, d * 0.56f), w, StrokeCap.Round)
                    drawCircle(ink, w / 2, Offset(d / 2, d * 0.74f))
                }
            }
        }
        val count = style.count
        when {
            count != null -> Text(
                if (count > 9) "9+" else "$count", color = ink, fontFamily = MonaSans, fontWeight = FontWeight.Bold,
                // 按圆的大小换算，不跟着系统字号变大。
                fontSize = with(LocalDensity.current) { (size * if (count > 9) 0.5f else 0.62f).toSp() },
            )
            style.icon != null && !style.active -> Icon(style.icon, size = size, tint = style.fill)
        }
    }
}

object Times {
    /** "3 小时前"。 */
    fun ago(t: Localizer, ms: Long): String {
        val f = RelativeDateTimeFormatter.getInstance(
            ULocale.forLocale(t.locale), null, RelativeDateTimeFormatter.Style.SHORT, DisplayContext.CAPITALIZATION_NONE,
        )
        val minutes = (System.currentTimeMillis() - ms) / 60_000
        val past = RelativeDateTimeFormatter.Direction.LAST
        return when {
            minutes < 1 -> f.format(RelativeDateTimeFormatter.Direction.PLAIN, RelativeDateTimeFormatter.AbsoluteUnit.NOW)
            minutes < 60 -> f.format(minutes.toDouble(), past, RelativeDateTimeFormatter.RelativeUnit.MINUTES)
            minutes < 24 * 60 -> f.format((minutes / 60).toDouble(), past, RelativeDateTimeFormatter.RelativeUnit.HOURS)
            else -> f.format((minutes / 1440).toDouble(), past, RelativeDateTimeFormatter.RelativeUnit.DAYS)
        }
    }

    /** "12月4日 周四 09:00"：定时任务接下来运行的时间。 */
    fun at(t: Localizer, ms: Long): String {
        val pattern = android.text.format.DateFormat.getBestDateTimePattern(t.locale, "MMMdEEEHHmm")
        return java.text.SimpleDateFormat(pattern, t.locale).format(java.util.Date(ms))
    }

    /** A time: "15:20" today, with the day otherwise (when usage resets or runs out). */
    fun clock(t: Localizer, ms: Long): String {
        val today = android.text.format.DateUtils.isToday(ms)
        val pattern = android.text.format.DateFormat.getBestDateTimePattern(t.locale, if (today) "HHmm" else "MMMdEEEHHmm")
        return java.text.SimpleDateFormat(pattern, t.locale).format(java.util.Date(ms))
    }

    /** "2 分钟"。 */
    fun lasting(t: Localizer, since: Long): String {
        val minutes = maxOf(1, (System.currentTimeMillis() - since) / 60_000)
        val measure = when {
            minutes < 60 -> Measure(minutes, MeasureUnit.MINUTE)
            minutes < 24 * 60 -> Measure(minutes / 60, MeasureUnit.HOUR)
            else -> Measure(minutes / 1440, MeasureUnit.DAY)
        }
        return MeasureFormat.getInstance(t.locale, MeasureFormat.FormatWidth.SHORT).format(measure)
    }
}
