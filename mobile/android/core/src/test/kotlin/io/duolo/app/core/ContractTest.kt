package io.duolo.app.core

import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonNull
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.boolean
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.contentOrNull
import kotlinx.serialization.json.decodeFromJsonElement
import kotlinx.serialization.json.int
import kotlinx.serialization.json.jsonArray
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive
import kotlinx.serialization.json.long
import kotlinx.serialization.json.put
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertThrows
import org.junit.Assert.assertTrue
import org.junit.Test
import java.util.Base64

private val JsonElement.string get() = jsonPrimitive.content

class WireContractTest {
    private val contract = Repo.json("mobile/contract/wire.json")

    @Test
    fun phoneMessagesMatchTheDesktop() {
        for (c in contract.at("phone").jsonArray) {
            val message = WireJson.decodeFromJsonElement<PhoneMessage>(c.at("json"))
            assertEquals(c.at("name").string, c.at("json"), message.toJson())
        }
    }

    /** Which commands are decisions (sent live, never queued), from the list all three share. */
    @Test
    fun decisionsAndIntentsMatchTheContract() {
        val live = contract.at("commands").at("live").jsonArray.map { it.string }
        val queued = contract.at("commands").at("queued").jsonArray.map { it.string }
        var seen = 0
        for (c in contract.at("phone").jsonArray) {
            val json = c.at("json")
            if (json.at("type").string != "command") continue
            val kind = json.at("command").at("type").string
            val message = WireJson.decodeFromJsonElement<PhoneMessage>(json) as PhoneMessage.Run
            assertTrue("$kind is in neither list", kind in live || kind in queued)
            assertEquals(kind, kind in live, message.command.isLive)
            seen++
        }
        assertTrue(seen > 20)
    }

    @Test
    fun desktopMessagesAreUnderstood() {
        val kinds = contract.at("desktop").jsonArray.mapNotNull { c ->
            when (val m = DesktopMessage.parse(c.at("json"))) {
                is DesktopMessage.OverviewChanged if m.overview.older != null -> "window".also {
                    // A window: what was left out is counted, the rows carry their versions, findings are only counted.
                    val o = m.overview
                    assertEquals(mapOf("shop" to 120, "ubuntu-shop" to 3), o.older)
                    assertTrue(o.olderPlans == 30 && o.projects[0].branches.isEmpty())
                    val review = o.tasks[1].review!!
                    assertTrue(o.tasks[1].v == "pT4n0cW2aRkH" && o.tasks[0].v.isEmpty() && review.findingsLeftOut)
                    assertTrue(review.waitingCount == 1 && review.unlookedCount == 1 && review.answered)
                    assertEquals("Qm9vRkluZGlu", review.findingsVersion(o.tasks[1]))
                }
                is DesktopMessage.OverviewChanged if m.overview.bot != null -> {
                    val o = m.overview
                    assertEquals(1L, o.bot)
                    assertTrue(!o.dispatchDisabled && !o.reviewsDisabled && !o.automationsDisabled)
                    assertNull(o.theme)
                    assertEquals("proposed", o.plans[0].status)
                    assertEquals(listOf(true, false), o.plans[0].items.map { it.review })
                    assertEquals("Add GET /orders/export that streams CSV", o.plans[0].items[0].prompt)
                    assertEquals("Docs only", o.plans[0].items[1].reviewNote)
                    val automations = o.plans[0].automations
                    assertEquals(listOf(false, true), automations.map { it.remove })
                    assertEquals("0 9 * * 1-5", automations[0].cron)
                    assertEquals(2, automations[0].nextRuns.size)
                    assertEquals(4L, automations[1].task)
                    assertEquals("Nightly audit", o.tasks[1].automation)
                    val actions = o.plans[0].actions
                    assertEquals(listOf("worktree.clean", "task.archive"), actions.map { it.kind })
                    assertEquals(listOf(4L, null), listOf(actions[0].task, actions[0].status))
                    assertEquals(listOf("hard", "failed"), listOf(actions[1].risk, actions[1].status))
                    assertTrue(actions[1].note.isNotEmpty() && !o.plans[0].direct)
                    assertEquals(null, o.tasks[0].automation)
                    val audit = o.automations[0]
                    assertEquals(listOf(false, true), listOf(audit.enabled, audit.autoPaused))
                    assertEquals(listOf("failed", "skipped"), audit.runs.map { it.status })
                    assertEquals("missed", audit.runs[1].reason)
                    val review = o.tasks[1].review!!
                    assertEquals(2, review.round)
                    assertEquals("touches payments", review.reason)
                    assertEquals(listOf(false, true, false), review.findings.map { it.awaitsYou })
                    assertEquals(listOf(true, false, false), review.findings.map { it.sent })
                    assertTrue(o.plans[1].auto && o.plans[1].status == "approved" && !o.plans[0].auto)
                    val home = o.botHome!!
                    assertEquals(listOf("progress", "split"), home.groups[0].entries.map { it.id })
                    assertTrue(home.groups[0].entries[0].send && !home.groups[0].entries[1].send)
                    assertEquals(listOf("progress"), home.quick)
                    assertEquals(listOf("How is everything going?"), home.shortcuts.map { it.say })
                    assertEquals(4L, home.wakes[0].id)
                    assertEquals("when #15 stops", home.wakes[0].`when`)
                    assertEquals(listOf("Merge", "Open a PR", "Not yet"), o.botAsk?.options)
                    // What a newer computer adds: what it can do, whether an agent reviews, the running review, earlier rounds.
                    assertTrue(Feature.REVIEW_WITH in o.features)
                    assertEquals(listOf(true, true, false), o.agents.map { it.reviews })
                    assertEquals(57L, o.tasks[1].reviewRun)
                    assertEquals("Rounding of amounts", review.focus)
                    assertEquals(listOf(1), review.earlier)
                    assertEquals(listOf(false, false, false), review.findings.map { it.toSend })
                    // Handing over: whether it runs in the folder itself, who can pick up their own conversation, its account.
                    assertTrue(o.tasks[0].inPlace && !o.tasks[1].inPlace && o.tasks[0].resumable.isEmpty())
                    assertEquals(listOf("codex"), o.tasks[1].resumable)
                    assertEquals("9f86d081884c7d65", o.tasks[1].account)
                    assertTrue(o.tasks[0].account == null && Feature.ACCOUNTS in o.features && Feature.HANDOFF in o.features)
                    // What the writer has not read yet.
                    val unread = o.tasks[1].unread
                    assertEquals(listOf(7L, 8L), unread.map { it.id })
                    assertTrue(unread[0].held && unread[0].removable && unread[0].images == 1 && !unread[1].held && !unread[1].removable)
                    assertTrue(unread[0].says(" Also lint\n") && !unread[1].says("Also lint") && o.tasks[0].unread.isEmpty())
                    // Each message sent from here is one of its own, the next time too, until it is no longer listed.
                    val counted = mutableSetOf<Long>()
                    assertEquals(setOf(1), UnreadMessage.listed(listOf("Other", "Also lint", "Also lint"), unread, counted))
                    assertEquals(setOf(1), UnreadMessage.listed(listOf("Also lint", "And test"), unread, counted))
                    assertEquals(setOf(7L, 8L), counted)
                    assertTrue(UnreadMessage.listed(listOf("Also lint"), emptyList(), counted).isEmpty() && counted.isEmpty())
                    null
                }
                is DesktopMessage.OverviewChanged -> {
                    assertTrue(m.overview.dispatchDisabled && m.overview.reviewsDisabled && m.overview.automationsDisabled)
                    assertEquals(7, m.overview.rev)
                    assertEquals(listOf("main", "develop"), m.overview.projects[0].branches)
                    // A project of several repositories, quick tasks, and projects being added from a phone.
                    val o = m.overview
                    assertTrue(o.projects[0].repos == listOf("api", "web") && !o.projects[0].quick && o.projects[1].repos.isEmpty())
                    assertTrue(o.projects[0].repoBases == mapOf("web" to "release") && o.projects[1].repoBases.isEmpty())
                    assertTrue(o.projects[2].quick && o.projects[2].id == "@quick")
                    assertEquals(listOf("docs", "private", "notes"), o.adding.map { it.name })
                    assertTrue(o.adding[0].percent == 42 && o.adding[1].error != null && o.adding[2].url == null && o.adding[2].percent == null)
                    // A task on a WSL host: numbered by the computer, labelled with the host.
                    assertNull(m.overview.projects[0].host)
                    assertEquals("shop", m.overview.projects[0].label)
                    assertEquals("shop · Ubuntu", m.overview.projects[1].label)
                    assertTrue(m.overview.features.isEmpty() && m.overview.agents[0].reviews == null)
                    // An agent added in the computer's Settings: its icon's hash, to ask for.
                    assertEquals(listOf(null, null, "3f2a9c0b1d4e5f60"), m.overview.agents.map { it.icon })
                    assertEquals(listOf(Feature.REVIEW_ROUNDS), m.overview.projects[1].missing)
                    assertEquals(737_561_848_840_199L, m.overview.tasks[3].id)
                    assertEquals("Ubuntu", m.overview.tasks[3].host)
                    assertEquals(m.overview.projects[1].id, m.overview.tasks[3].project)
                    assertEquals(42L, m.overview.tasks[0].prompt?.seq)
                    assertEquals(null, m.overview.tasks[0].screen)
                    assertEquals("Pick one\n❯ Red\n  Blue", m.overview.tasks[2].screen)
                    assertEquals(96, m.overview.tasks[0].diff?.insertions)
                    assertEquals(2, m.overview.tasks[1].review?.issues)
                    assertEquals(VoiceOverview(true, listOf("Tauri", "Claude Code"), true), m.overview.voice)
                    val theme = m.overview.theme!!
                    assertEquals(mapOf("bg" to 0xFFF5F7L, "text" to 0x3B2A2FL, "green" to 0x07C160L, "greenText" to 0x3B6A4AL), theme.colors(false))
                    assertEquals(0x1E1E2EL, theme.colors(true)["bg"])
                    assertNull(theme.colors(true)["dim"])
                    "overview"
                }
                is DesktopMessage.Events if c.at("name").string == "a first page fetched" -> {
                    assertEquals(listOf(42L), m.events.map { it.seq })
                    assertEquals("e2", m.request)
                    "page"
                }
                is DesktopMessage.Events if c.at("name").string == "message with images" -> {
                    val image = m.events[0].images.single()
                    assertEquals(TaskEvent.Kind.Message(true, "Why is this red?"), m.events[0].kind)
                    assertEquals(MessageImage("q3Zt0123456789-_abcd", "image/jpeg", 1536, 2048, 412345, image.sha256), image)
                    assertEquals(listOf(image), Timeline(m.events).images[12L])
                    "images"
                }
                is DesktopMessage.Events -> {
                    assertEquals((1L..13L).toList(), m.events.map { it.seq })
                    assertEquals(TaskEvent.PromptTransform("Export orders as CSV", listOf("acme.csv")), m.events[2].transform)
                    assertTrue(m.events.none { it.kind == TaskEvent.Kind.Unknown })
                    assertEquals(TaskEvent.Kind.Prompt("Proceed?", "pnpm test", listOf("Yes", "No")), m.events[6].kind)
                    assertEquals(TaskEvent.Kind.FreshSession(40002, 200_000), m.events[11].kind)
                    assertEquals(TaskEvent.Kind.WriterChanged, m.events[12].kind)
                    assertEquals(c.at("json").at("events"), JsonArray(m.events.map { it.raw }))
                    "events"
                }
                is DesktopMessage.Review -> "review".also { assertTrue(m.output.startsWith("[ISSUES 2]")) }
                is DesktopMessage.Result -> "result".also {
                    when (m.id) {
                        "c-1" -> assertEquals(9L, m.result.task)
                        "c-pr" -> assertEquals("https://github.com/acme/shop/pull/12", m.result.url)
                        else -> assertEquals("promptChanged", m.result.error)
                    }
                }
                is DesktopMessage.Notify -> "notify".also {
                    val n = m.notice
                    when (n.reason) {
                        "plan" -> assertTrue(n.plan == 2L && n.badge == 2 && n.at == 1_795_370_000_000 && !n.planSafe)
                        "decide" -> assertTrue(n.round == 2 && n.state == "issues")
                        "summary" -> assertTrue(n.isSummary && n.task == 0L && n.done == 3 && n.waiting == 1 && n.isUrgent)
                        else -> assertEquals(Notice(3, "shop", "Export orders as CSV", false, "needs_you", 0, "Do you want to proceed?"), n)
                    }
                }
                is DesktopMessage.ReviewRound -> "reviewRound".also {
                    assertTrue(m.task == 4L && m.round == 1 && (m.request == "r8") == (m.review != null))
                    if (m.review == null) assertTrue(m.output.isEmpty()) else assertTrue(m.review!!.findings.size == 1 && m.output.startsWith("[ISSUES 2]"))
                    assertTrue(m.review == null || m.review!!.staleBase == "release")
                    assertEquals(c.at("name").jsonPrimitive.content, "couldn't" in c.at("name").jsonPrimitive.content, m.unavailable)
                }
                is DesktopMessage.TokenUsage -> "tokenUsage".also {
                    val r = m.report
                    if (r.request == null) {
                        assertTrue(r.hourly && r.days == 1 && r.total.total == 0L && r.agents.isEmpty() && r.buckets.isEmpty())
                    } else {
                        assertTrue(r.request == "t-1" && r.days == 2 && !r.hourly && r.sessions == 12 && r.total.total == 10_000L)
                        assertEquals(listOf("claude", "codex"), r.agents.map { it.agent })
                        assertTrue(r.agents[0].color == "#d97757" && r.agents[1].color == null)
                        assertTrue(r.models[1].model == "gpt-5.5" && r.models[1].tokens.cacheRead == 2000L)
                        assertEquals(listOf(listOf(3000L, 0L), listOf(4750L, 2250L)), r.buckets.map { it.agents })
                        assertEquals(1_795_334_400L, r.buckets[1].start)
                    }
                }
                is DesktopMessage.Accounts -> "accounts".also {
                    val a = m.accounts
                    if (a.agents.isEmpty() && a.request != null) {
                        // The checked answer to a named request.
                        assertTrue(a.request == "r-7" && a.checked && a.autoSwitch)
                        return@also
                    }
                    if (a.agents.isEmpty()) {
                        assertTrue(!a.autoSwitch && a.at == 1_795_370_000_000 && a.request == null && !a.checked)
                        return@also
                    }
                    assertTrue(a.autoSwitch && a.agents.all { it.usage })
                    assertEquals(listOf("claude", "codex"), a.agents.map { it.agent.kind })
                    val claude = a.agents[0].accounts
                    assertEquals(listOf("", "9f86d081884c7d65", "60303ae22b998861"), claude.map { it.id })
                    assertEquals(listOf(false, true, false), claude.map { it.chosen })
                    assertTrue(claude[1].name == "Work" && claude[1].number == 1 && claude[1].paused && claude[0].name.isEmpty())
                    assertTrue(claude[0].exhaustedAt == 1_795_369_000_000 && claude[0].windows[0].level == "critical" && claude[0].windows[1].model == "Opus")
                    assertEquals(ExtraUsageOverview("spend", currency = "USD", spent = 12.5, limit = 50.25), claude[0].extra)
                    assertTrue(claude[1].inUse == 2 && claude[1].windows[0].percent == 82.5 && claude[1].windows[0].runsOutAt == 1_795_370_900_000)
                    assertEquals(ExtraUsageOverview("balance", currency = "CNY", balance = 42.5), claude[1].extra)
                    assertTrue(claude[2].signedIn == false && claude[2].problem == "signedOut" && claude[2].email.isEmpty() && claude[2].checkedAt == null)
                    val codex = a.agents[1].accounts[0]
                    assertEquals(ExtraUsageOverview("credits", balance = 3.75), codex.extra)
                    assertTrue(codex.resetCredits == 2 && codex.renewsAt == 1_797_753_600_000L && codex.windows.isEmpty() && codex.plan == "Plus" && codex.problem == "expired")
                }
                is DesktopMessage.Changes -> "changes".also {
                    val changes = m.changes
                    assertEquals(if (changes == null) null else "r3", m.request)
                    if (changes == null) {
                        assertEquals("needsGit", m.error)
                        return@also
                    }
                    assertNull(m.error)
                    assertTrue(m.task == 4L && changes.from == "a1b2c3" && changes.to == "d4e5f6" && changes.more == 2 && changes.uncommitted && changes.commits == 3)
                    assertEquals(listOf("modified", "renamed", "added"), changes.files.map { it.kind })
                    assertTrue(changes.files[1].oldPath == "src/basket.rs" && changes.files[0].insertions == 12 && changes.files[2].binary && !changes.files[0].binary)
                    assertTrue(changes.files[0].name == "order.rs" && changes.files[0].folder == "src")
                }
                is DesktopMessage.FileDiff -> "fileDiff".also {
                    assertEquals("d4e5f6", m.to)
                    assertEquals(m.diff != null && m.path == "src/order.rs", m.request == "r4")
                    val diff = m.diff
                    if (diff == null) {
                        assertEquals("hostNotResponding", m.error)
                        return@also
                    }
                    if (m.path == "src/order.rs") {
                        val lines = diff.hunks[0].lines
                        assertTrue(diff.truncated && !diff.tooLarge && diff.hunks[0].section == "fn total(&self)" && diff.hunks[0].newStart == 40)
                        assertEquals(listOf("context", "deleted", "added"), lines.map { it.kind })
                        assertTrue(lines[1].new == null && lines[2].old == null && lines[2].new == 41)
                    } else {
                        assertTrue(diff.tooLarge && diff.hunks.isEmpty())
                    }
                }
                is DesktopMessage.OverviewPatched if m.patch.whole -> "overviewPatch".also {
                    val p = m.patch
                    assertTrue(p.rev == 22L && p.removed == listOf(5L, 6L) && p.deleted == listOf(6L) && p.keepOlder)
                    assertEquals(listOf(3L), p.olderTasks.map { it.id })
                    assertEquals("2", p.set["badge"].toString())
                }
                is DesktopMessage.TaskPage if m.request == "p9" -> "taskPage".also {
                    val form = m.tasks[0].prompt!!
                    assertTrue(form.options.isEmpty() && form.questions.size == 2 && form.questions[0].multi && form.questions[0].other)
                    assertTrue(form.questions[0].options[1] == FormOption("Green", "Leaves") && form.questions[1].takesWords)
                }
                is DesktopMessage.TaskPage -> "taskPage".also {
                    assertTrue(m.project == "shop" && m.more && m.tasks.size == 1 && m.tasks[0].v == "Kx8b2m0aZq1L" && m.rev == 1795370000000L && m.request == "p7")
                }
                is DesktopMessage.PlanHistory -> "planHistory".also {
                    assertTrue(!m.more && m.plans.map { it.id } == listOf(3L) && m.rev == 1795370000000L && m.request == "p8")
                    // Each task the plan made, as a row or only how far it got.
                    assertEquals(listOf(3L), m.tasks.map { it.id })
                    assertEquals(mapOf(5L to PlanTaskState("issues", 3)), m.states)
                    assertEquals(m.plans[0].items.mapNotNull { it.created }.toSet(), (m.tasks.map { it.id } + m.states.keys).toSet())
                    val rows = PlanProgress.of(m.plans[0], m.tasks, m.states).rows
                    assertEquals(listOf("needs_you" to 0, "issues" to 3), rows.map { it.state to it.issues })
                }
                is DesktopMessage.Branches -> "branches".also {
                    assertEquals(m.repo != null, m.request == "r5")
                    if (m.repo != null) {
                        assertTrue(m.project == "shop" && m.repo == "web" && m.branch == "main" && m.branches == listOf("main", "next"))
                    } else {
                        assertTrue(m.project == "shop" && m.branch == "main" && m.branches == listOf("main", "develop", "release/1.2"))
                    }
                }
                is DesktopMessage.Folders -> "folders".also {
                    if (m.error != null) {
                        assertTrue(m.path == "/gone" && m.error == "notAFolder" && m.parent == null && m.folders.isEmpty() && m.request == null)
                    } else {
                        assertTrue(m.path == "/Users/me/code" && m.parent == "/Users/me" && m.request == "f2")
                        assertEquals(listOf(FolderEntry("notes", "/Users/me/code/notes"), FolderEntry("shop", "/Users/me/code/shop", repo = true)), m.folders)
                    }
                }
                is DesktopMessage.Models -> "models".also {
                    assertTrue(m.agent == "claude" && m.request == "r6" && m.models.map { it.id } == listOf("opus", "sonnet") && m.models[0].default)
                    assertTrue(m.models[0].label == "Opus" && m.models[1].label == "sonnet" && !m.models[1].default)
                }
                is DesktopMessage.AgentIconCame -> "agentIcon".also {
                    val icon = m.icon
                    assertEquals("r7", m.request)
                    assertTrue(icon.kind == "my-agent" && icon.icon == "3f2a9c0b1d4e5f60" && icon.width == 24.5 && icon.height == 16.5)
                    assertEquals(listOf(IconPath("M0 0h4v4z", evenOdd = true), IconPath("M1 2L3 4", stroke = 1.5, cap = "round")), icon.paths)
                }
                is DesktopMessage.OverviewPatched -> "overviewPatch".also {
                    val p = m.patch
                    assertTrue(!p.whole && p.deleted.isEmpty())
                    assertTrue(p.rev == 21L && p.base == 20L && p.removed == listOf(5L) && p.order == listOf(3L, 4L) && p.tasks.size == 1)
                    assertEquals("2", p.set["badge"].toString())
                    assertEquals(JsonNull, p.set["theme"])
                }
                DesktopMessage.SyncAgain -> "syncAgain"
                DesktopMessage.Unknown -> "unknown"
            }
        }
        assertEquals(
            listOf(
                "overviewPatch", "overviewPatch", "overview", "window", "page", "images", "events", "review", "result", "result", "result", "notify", "notify", "notify", "notify", "reviewRound", "reviewRound",
                "reviewRound", "accounts", "accounts", "accounts", "tokenUsage", "tokenUsage", "changes", "changes", "fileDiff", "fileDiff", "fileDiff", "taskPage", "taskPage", "planHistory",
                "branches", "folders", "folders", "branches", "models", "agentIcon", "syncAgain",
            ),
            kinds,
        )
    }

    @Test
    fun newerDesktopsDoNotBreakOldPhones() {
        val cases = contract.at("tolerated").jsonArray
        assertEquals(DesktopMessage.Unknown, DesktopMessage.parse(cases[0].at("json")))
        val events = (DesktopMessage.parse(cases[1].at("json")) as DesktopMessage.Events).events
        assertEquals(TaskEvent.Kind.Unknown, events[0].kind)
        assertEquals(TaskEvent.Kind.Message(false, "hi"), events[1].kind)
        assertEquals("cube", events[0].raw.at("shape").string)
    }
}

class CryptoContractTest {
    private val contract = Repo.json("mobile/contract/crypto.json")
    private fun bytes(v: JsonElement) = Base64.getDecoder().decode(v.string)
    private fun channel() =
        SecureChannel(bytes(contract.at("phone").at("privateKey")), bytes(contract.at("desktop").at("publicKey")), bytes(contract.at("secret")))

    @Test
    fun matchesTheReferenceVectors() {
        val channel = channel()
        for (m in contract.at("messages").jsonArray) {
            val (id, from, to) = listOf("id", "from", "to").map { m.at(it).string }
            val plaintext = m.at("plaintext").string.toByteArray()
            if (m.at("direction").string == "phoneToDesktop") {
                assertEquals(m.at("body").string, channel.seal(plaintext, id, from, to, bytes(m.at("nonce"))))
            } else {
                assertEquals(m.at("plaintext").string, channel.open(m.at("body").string, id, from, to).decodeToString())
            }
        }
    }

    /** Large messages to a phone that reads `deflate` were deflated before they were sealed (a body starting with 2). */
    @Test
    fun opensDeflatedMessages() {
        val channel = channel()
        assertEquals(2, contract.at("deflated").jsonArray.size)
        for (m in contract.at("deflated").jsonArray) {
            val (id, from, to) = listOf("id", "from", "to").map { m.at(it).string }
            assertEquals(m.at("plaintext").string, channel.open(m.at("body").string, id, from, to).decodeToString())
        }
    }

    @Test
    fun sealsImagesLikeTheContract() {
        for (b in contract.at("blobs").jsonArray) {
            val (key, plaintext, body) = listOf("key", "plaintext", "body").map { bytes(b.at(it)) }
            val id = b.at("id").string
            assertArrayEquals(body, ImageSeal.seal(plaintext, key, id, bytes(b.at("nonce"))))
            assertArrayEquals(plaintext, ImageSeal.open(body, key, id))
            assertTrue("bound to its id", runCatching { ImageSeal.open(body, key, "another-image-id") }.isFailure)
        }
    }

    @Test
    fun rejectsAnythingChanged() {
        val channel = channel()
        val body = contract.at("messages").jsonArray[1].at("body").string
        fun fails(body: String, id: String = "m-2", from: String = "desktop-1", to: String = "phone-1") =
            runCatching { channel.open(body, id, from, to) }.exceptionOrNull() is SecureChannel.BadMessage
        assertTrue(!fails(body))
        assertTrue("换编号重放", fails(body, id = "m-9"))
        assertTrue(fails(body, from = "desktop-2") && fails(body, to = "phone-2"))
        assertTrue(fails("") && fails("AQ==") && fails("not base64"))
        for ((index, what) in listOf(-1 to "内容", 0 to "版本")) {
            val data = Base64.getDecoder().decode(body)
            val i = if (index < 0) data.lastIndex else index
            data[i] = (data[i].toInt() xor 3).toByte()
            assertTrue(what, fails(Base64.getEncoder().encodeToString(data)))
        }
    }

    @Test
    fun rejectsBadKeys() {
        val mine = DeviceKey()
        assertThrows(SecureChannel.BadKey::class.java) { SecureChannel(mine.privateKey, ByteArray(32), ByteArray(32) { 1 }) }
        assertThrows(SecureChannel.BadKey::class.java) { SecureChannel(mine.privateKey, DeviceKey().publicKey, ByteArray(8)) }
        val other = SecureChannel(bytes(contract.at("phone").at("privateKey")), bytes(contract.at("desktop").at("publicKey")), ByteArray(32) { 9 })
        val body = contract.at("messages").jsonArray[1].at("body").string
        assertThrows(SecureChannel.BadMessage::class.java) { other.open(body, "m-2", "desktop-1", "phone-1") }
    }
}

class BehaviorContractTest {
    private val contract = Repo.json("mobile/contract/behavior.json")

    @Test
    fun overviewPatches() {
        for (c in contract.at("overviewPatch").at("cases").jsonArray) {
            val patch = OverviewPatch.parse(c.at("patch").jsonObject)
            assertEquals(c.at("name").toString(), c.at("next"), patch.apply(c.at("base").jsonObject))
        }
    }

    @Test
    fun outboxStatus() {
        for (c in contract.at("outboxStatus").at("cases").jsonArray) {
            val state = if (c.at("state").jsonPrimitive.content == "sent") OutboxItem.State.sent else OutboxItem.State.queued
            val item = OutboxItem("c", Command.OpenBot, 0, state)
            val out = item.status(c.at("computerOnline").jsonPrimitive.boolean, c.at("waited").jsonPrimitive.long * 1000)
            assertEquals(c.toString(), c.at("out").jsonArray.map { it.jsonPrimitive.content }, out)
        }
    }

    /** 样例里只写关心的字段，其余补默认值。 */
    private fun task(partial: JsonElement): TaskOverview {
        val agent = buildJsonObject {
            put("kind", "claude")
            put("name", "Claude")
        }
        val defaults = mapOf(
            "id" to JsonPrimitive(1), "project" to JsonPrimitive("shop"), "title" to JsonPrimitive("t"), "writer" to agent, "reviewer" to agent,
            "updatedAt" to JsonPrimitive(0),
        )
        return WireJson.decodeFromJsonElement(JsonObject(defaults + partial.jsonObject))
    }

    @Test
    fun botAccountChoices() {
        val fixture = contract.at("botAccount")
        val accounts = WireJson.decodeFromJsonElement<List<AccountOverview>>(fixture.at("accounts"))
        for (c in fixture.at("cases").jsonArray) {
            val row = task(c.at("task"))
            val pick = c.at("pick").jsonPrimitive.contentOrNull
            assertEquals(c.toString(), c.at("saved").jsonPrimitive.contentOrNull, Usage.savedAccount(row))
            assertEquals(c.toString(), c.at("canSwitch").jsonPrimitive.boolean, Usage.canSwitch(row, pick, accounts))
        }
    }

    @Test
    fun findingPicks() {
        for (c in contract.at("findingPicks").at("cases").jsonArray) {
            val review = WireJson.decodeFromJsonElement<ReviewOverview>(
                JsonObject(mapOf("finishedAt" to JsonPrimitive(1), "ok" to JsonPrimitive(true), "verdict" to c.at("verdict"), "findings" to c.at("findings"))),
            )
            assertEquals(c.at("name").string, c.at("picks").jsonArray.map { it.jsonPrimitive.int }.toSet(), review.defaultPicks)
        }
    }

    @Test
    fun previews() {
        for (c in contract.at("preview").jsonArray) assertEquals(c.at("in").string, c.at("out").string, Excerpt.first(c.at("in").string))
    }

    @Test
    fun markdownBlocks() {
        fun strings(list: List<String>) = JsonArray(list.map(::JsonPrimitive))
        fun json(block: MarkdownBlock): JsonElement = when (block) {
            is MarkdownBlock.Paragraph -> buildJsonObject { put("paragraph", block.text) }
            is MarkdownBlock.Heading -> buildJsonObject { put("heading", block.text) }
            is MarkdownBlock.Item -> buildJsonObject {
                put("item", block.text)
                put("marker", block.marker)
            }
            is MarkdownBlock.Code -> buildJsonObject { put("code", block.text) }
            is MarkdownBlock.Table -> buildJsonObject {
                put("table", buildJsonObject {
                    put("header", strings(block.table.header))
                    put("align", strings(block.table.alignments.map { it.name.lowercase() }))
                    put("rows", JsonArray(block.table.rows.map(::strings)))
                })
            }
        }
        for (c in contract.at("markdown").jsonArray) {
            assertEquals(c.at("name").string, c.at("blocks"), JsonArray(MarkdownBlocks.parse(c.at("in").string).map(::json)))
        }
    }

    @Test
    fun rows() {
        for (c in contract.at("rows").jsonArray) {
            // 状态由电脑算好（Rust 的测试核对规则），这里核对分组和第二行。
            val row = TaskRow(task(JsonObject(c.at("task").jsonObject + ("state" to c.at("state")))))
            val name = c.at("name").string
            assertEquals(name, c.at("state").string, row.state.code)
            assertEquals(name, c.at("group").string, row.group.name.lowercase())
            assertEquals(name, c.at("detail").string, row.detail)
        }
    }

    @Test
    fun plans() {
        for (c in contract.at("plans").at("cases").jsonArray) {
            val plan = buildJsonObject {
                put("id", 1)
                put("status", c.at("plan").at("status"))
                put("items", JsonArray(c.at("plan").at("items").jsonArray.map { item ->
                    val agent = buildJsonObject {
                        put("kind", "claude")
                        put("name", "Claude")
                    }
                    JsonObject(item.jsonObject + mapOf("writer" to agent, "reviewer" to agent))
                }))
                put("actions", JsonArray((c.at("plan").jsonObject["actions"]?.jsonArray ?: JsonArray(emptyList())).map { action ->
                    JsonObject(action.jsonObject + mapOf("kind" to JsonPrimitive("worktree.clean"), "title" to JsonPrimitive("Clean")))
                }))
            }
            val tasks = c.at("tasks").jsonArray.map(::task)
            val p = PlanProgress.of(WireJson.decodeFromJsonElement(plan), tasks)
            val out = c.at("out")
            val name = c.at("name").string
            val rows = JsonArray(p.rows.map { r ->
                buildJsonObject {
                    put("task", r.id)
                    put("state", r.state)
                    put("done", r.done)
                }
            })
            assertEquals(name, out.at("rows"), rows)
            assertEquals(name, out.at("done").jsonPrimitive.int, p.done)
            assertEquals(name, out.at("total").jsonPrimitive.int, p.total)
            assertEquals(name, out.at("finished").jsonPrimitive.boolean, p.finished)
            assertEquals(name, out.at("group").string, p.group.name.lowercase())
        }
    }

    @Test
    fun pending() {
        val agent = buildJsonObject {
            put("kind", "claude")
            put("name", "Claude")
        }
        for (c in contract.at("pending").at("cases").jsonArray) {
            val plans = c.at("plans").jsonArray.map { p ->
                val items = JsonArray(p.at("items").jsonArray.map { i ->
                    JsonObject(i.jsonObject + mapOf("title" to JsonPrimitive("Part"), "writer" to agent, "reviewer" to agent))
                })
                WireJson.decodeFromJsonElement<PlanOverview>(JsonObject(p.jsonObject + mapOf("items" to items)))
            }
            val tasks = c.at("tasks").jsonArray.map { t ->
                val fields = t.jsonObject.toMutableMap()
                fields["status"] = JsonPrimitive("idle")
                val screen = fields.remove("screen") == JsonPrimitive(true)
                fields["state"] = JsonPrimitive(if (fields["prompt"] == JsonPrimitive(true) || screen) "needs_you" else "written")
                if (screen) fields["screen"] = JsonPrimitive("Pick one\n❯ Red")
                if (fields.remove("prompt") == JsonPrimitive(true)) {
                    fields["prompt"] = buildJsonObject {
                        put("seq", 1)
                        put("question", "Keep it?")
                        put("detail", "")
                        put("options", JsonArray(listOf(JsonPrimitive("Yes"))))
                    }
                }
                fields.remove("findings")?.let { findings ->
                    fields["review"] = buildJsonObject {
                        put("finishedAt", 1)
                        put("ok", true)
                        put("verdict", "issues")
                        put("issues", 1)
                        put("summary", "")
                        put("findings", JsonArray(findings.jsonArray.mapIndexed { n, f ->
                            JsonObject(f.jsonObject + mapOf("id" to JsonPrimitive(n + 1), "severity" to JsonPrimitive("critical"), "text" to JsonPrimitive("x")))
                        }))
                    }
                }
                task(JsonObject(fields))
            }
            val ask = c.jsonObject["ask"]?.let { WireJson.decodeFromJsonElement<BotAskOverview>(it) }
            assertEquals(c.at("name").string, c.at("out").jsonArray.map { it.string }, Pending.of(plans, tasks, ask).map { it.key })
        }
    }

    @Test
    fun botAsks() {
        for (c in contract.at("botAsk").at("cases").jsonArray) assertEquals(c.at("name").string, c.at("shown").string, BotAsk.shown(c.at("text").string))
    }

    @Test
    fun botIcons() {
        val icons = contract.at("botIcons")
        assertEquals(icons.at("map").jsonObject.mapValues { it.value.string }, BotIcon.map)
        for (c in icons.at("cases").jsonArray) assertEquals(c.jsonArray[1].string, BotIcon.phone(c.jsonArray[0].string))
    }

    @Test
    fun order() {
        val tasks = contract.at("sort").at("tasks").jsonArray.map(::task)
        assertEquals(contract.at("sort").at("order").jsonArray.map { it.jsonPrimitive.long }, TaskRow.rows(tasks).map { it.id })
    }

    @Test
    fun greeting() {
        for (c in contract.at("greeting").at("cases").jsonArray) {
            val (hour, key) = c.jsonArray
            assertEquals("$hour", key.jsonPrimitive.content, BotGreeting.key(hour.jsonPrimitive.int))
        }
    }

    @Test
    fun crew() {
        val crew = contract.at("crew")
        val tasks = crew.at("tasks").jsonArray.map(::task)
        assertEquals(crew.at("out").jsonArray.map { it.jsonPrimitive.long }, TaskRow.crew(TaskRow.rows(tasks), crew.at("now").jsonPrimitive.long).map { it.id })
        for (c in crew.at("summaries").jsonArray) {
            val summary = TaskRow.crewSummary(TaskRow.rows(c.at("tasks").jsonArray.map(::task)))
            val want = (c.jsonObject["summary"] as? JsonObject)?.let {
                CrewSummary(CrewSummary.Kind.valueOf(it.getValue("kind").jsonPrimitive.content.replaceFirstChar(Char::uppercase)), it.getValue("count").jsonPrimitive.int)
            }
            assertEquals(c.at("name").string, want, summary)
        }
    }

    @Test
    fun folds() {
        val c = contract.at("folds")
        val (rows, folds) = TaskRow.fold(TaskRow.rows(c.at("tasks").jsonArray.map(::task)))
        assertEquals(c.at("rows").jsonArray.map { it.jsonPrimitive.long }, rows.map { it.id })
        assertEquals(c.at("folds").jsonArray.map { it.at("name").string }, folds.map { it.name })
        assertEquals(c.at("folds").jsonArray.map { it.at("project").string }, folds.map { it.project })
        for ((fold, want) in folds.zip(c.at("folds").jsonArray)) {
            assertEquals(fold.name, want.at("rows").jsonArray.map { it.jsonPrimitive.long }, fold.rows.map { it.id })
            assertEquals(fold.name, want.at("active").jsonPrimitive.int, fold.active)
        }
    }

    @Test
    fun timelines() {
        for (c in contract.at("timeline").jsonArray) {
            val t = Timeline(c.at("events").jsonArray.map { TaskEvent.parse(it.jsonObject) })
            fun show(s: Timeline.Step) = "${s.kind.name.lowercase()} ${s.target}"
            fun json(item: Timeline.Item): JsonObject =
                buildJsonObject {
                    put("seq", item.seq)
                    when (item) {
                        is Timeline.Item.Notices -> {
                            put("kind", "notices")
                            put("items", JsonArray(item.items.map(::json)))
                        }
                        is Timeline.Item.User -> {
                            put("kind", "user")
                            put("text", item.text)
                        }
                        is Timeline.Item.Agent -> {
                            put("kind", "agent")
                            put("text", item.text)
                        }
                        is Timeline.Item.Steps -> {
                            val n = Timeline.Counts.of(item.steps)
                            put("kind", "steps")
                            put("read", n.read)
                            put("edit", n.edit)
                            put("run", n.run)
                            put("other", n.other)
                            put("steps", JsonArray(item.steps.map { JsonPrimitive(show(it)) }))
                        }
                        is Timeline.Item.Review -> {
                            put("kind", "review")
                            put("reviewer", item.reviewer)
                            put("ok", item.ok)
                            put("verdict", item.verdict)
                            put("issues", item.issues)
                            put("summary", item.summary)
                        }
                        is Timeline.Item.Fresh -> {
                            put("kind", "fresh")
                            put("tokens", item.tokens)
                            put("window", item.window)
                            put("current", item.current)
                        }
                        is Timeline.Item.Notice -> {
                            put("kind", "notice")
                            put("text", item.text)
                        }
                        is Timeline.Item.Error -> {
                            put("kind", "error")
                            put("text", item.text)
                        }
                        is Timeline.Item.Account -> {
                            put("kind", "account")
                            put("note", item.note)
                            put("resetsAt", item.resetsAt)
                        }
                    }
                }
            val items = t.items.map(::json)
            assertEquals(c.at("name").string, c.at("items"), JsonArray(items))
            assertEquals(c.at("activity").jsonPrimitive.contentOrNull, t.activity?.let(::show))
            val diff = c.at("diff").takeIf { it != JsonNull }?.jsonArray?.map { it.jsonPrimitive.int }
            assertEquals(diff, t.diff?.let { listOf(it.files, it.insertions, it.deletions) })
            assertEquals(c.at("closed").jsonPrimitive.boolean, t.closed)
            assertEquals(c.jsonObject["earlier"]?.jsonPrimitive?.int ?: 0, t.earlier.size)
        }
    }

    @Test
    fun pairingLinks() {
        val base64 = Base64.getEncoder()
        for (c in contract.at("pairing").at("valid").jsonArray) {
            val link = PairingLink.parse(c.at("link").string)!!
            assertEquals(c.at("server").string, link.server)
            assertEquals(c.at("code").string, link.code)
            assertEquals(c.at("key").string, base64.encodeToString(link.desktopKey))
            assertEquals(c.at("secret").string, base64.encodeToString(link.secret))
        }
        for (c in contract.at("pairing").at("invalid").jsonArray) assertNull(c.at("why").string, PairingLink.parse(c.at("link").string))
        assertNull(PairingLink.parse(""))
        assertNull(PairingLink.parse("not a link at all %%"))
    }

    @Test
    fun appUpdates() {
        val rules = contract.at("appUpdate")
        assertEquals(rules.at("everyMs").jsonPrimitive.long, AppUpdate.EVERY_MS)
        assertEquals(rules.at("retryMs").jsonPrimitive.long, AppUpdate.RETRY_MS)
        for (c in rules.at("due").jsonArray) {
            val askedAt = (c.at("askedAt") as? JsonPrimitive)?.contentOrNull?.toLong()
            assertEquals(c.at("why").string, c.at("due").jsonPrimitive.boolean, AppUpdate.isDue(askedAt, c.at("answered").jsonPrimitive.boolean, c.at("now").jsonPrimitive.long))
        }
        for (c in rules.at("newer").jsonArray) {
            val (latest, installed) = c.at("latest").string to c.at("installed").string
            assertEquals("$latest > $installed", c.at("newer").jsonPrimitive.boolean, AppUpdate.isNewer(latest, installed))
        }
        for (c in rules.at("offers").jsonArray) {
            val offer = AppUpdate.offer(
                c.at("platform").string, c.at("fromPlay").jsonPrimitive.boolean, c.at("installed").string,
                WireJson.decodeFromJsonElement(AppUpdate.Latest.serializer(), c.at("latest")),
                (c.at("dismissed") as? JsonPrimitive)?.contentOrNull,
            )
            val expected = (c.at("offer") as? JsonObject)?.let { AppUpdate.Offer(it.at("version").string, it.at("url").string) }
            assertEquals(c.at("why").string, expected, offer)
        }
        for (link in rules.at("installLinks").at("yes").jsonArray) assertTrue(link.string, AppUpdate.isInstallLink(link.string))
        for (link in rules.at("installLinks").at("no").jsonArray) assertTrue(link.string, !AppUpdate.isInstallLink(link.string))
    }

    @Test
    fun plurals() {
        val dir = Repo.root.resolve("locales")
        for (c in contract.at("plurals").at("cases").jsonArray) {
            val code = c.at("code").string
            // The cases are texts, not keys: a missing key comes back as itself.
            val t = Localizer(code) { dir.resolve(it).inputStream() }
            assertEquals("$code ${c.at("n")}", c.at("expect").string, t(c.at("text").string, "n" to c.at("n").jsonPrimitive.int))
        }
    }

    @Test
    fun locales() {
        for (c in contract.at("locales").jsonArray) assertEquals(c.at("code").string, Localizer.match(c.at("tags").jsonArray.map { it.string }))
    }

    @Test
    fun everyLanguageHasEveryKey() {
        val dir = Repo.root.resolve("locales")
        fun keys(code: String) = WireJson.decodeFromString<Map<String, String>>(dir.resolve("$code.json").readText()).keys
        for ((code, _) in Localizer.locales) {
            val t = Localizer(code) { dir.resolve(it).inputStream() }
            assertNotEquals(code, "mobile.send", t("mobile.send"))
            assertEquals(code, keys("en"), keys(code))
        }
        val zh = Localizer("zh-CN") { dir.resolve(it).inputStream() }
        assertEquals("2 项需要处理", zh("state.issues", "count" to 2))
        assertEquals("no.such.key", zh("no.such.key"))
        assertTrue("weird" in zh.error("weird"))
        // The phone gets only the code, so the plugin's name is never shown as a raw placeholder.
        for ((code, _) in Localizer.locales) {
            val t = Localizer(code) { dir.resolve(it).inputStream() }
            assertEquals(code, t("error.pluginUnavailableUnnamed"), t.error("pluginUnavailable"))
            assertTrue(code, "{" !in t.error("pluginUnavailable"))
            assertEquals(code, t("error.hostTooOldUnnamed"), t.error("hostTooOld"))
            assertTrue(code, "{" !in t.error("hostTooOld"))
            assertEquals(code, t("error.findingNotFoundUnnamed"), t.error("findingNotFound"))
            assertEquals(code, t("error.pathExistsUnnamed"), t.error("pathExists"))
            assertTrue(code, "{" !in t.error("pathExists"))
        }
    }

    @Test
    fun backoff() {
        val delays = contract.at("backoff").at("delays").jsonArray.map { it.jsonPrimitive.long }
        assertEquals(delays, delays.indices.map { Backoff.delay(it) })
    }
}
