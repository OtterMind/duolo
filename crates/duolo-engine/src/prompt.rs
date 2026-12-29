//! 从 Agent 的终端画面里认出"等你选"的提示：问题、上下文（例如要运行的命令）和带编号的选项。
//!
//! Claude Code 的确认框大致是：
//!
//! ```text
//! │ Bash command                         │
//! │   pnpm test --filter orders          │
//! │ Do you want to proceed?              │
//! │ ❯ 1. Yes                             │
//! │   2. Yes, and don't ask again …      │
//! │   3. No, and tell Claude what to do  │
//! ```
//!
//! 选项用数字键选，所以回答时把选项的编号发给 Agent 就行。
//!
//! Hermes draws its approvals in a double-line box (`║ ▸ 1. Allow once ║`); Kimi Code marks the highlighted
//! option with `▶`, Gemini CLI with a dot (`● 1. Allow once`).
//!
//! 也认单选框写法（Grok）：`1 (○) Always allow`、`3 (●) Yes, proceed`，编号可以不连续，按画面上的编号按键；
//! 没有编号的选项选不了，不算。
//!
//! A list of checkboxes (`1. [ ] Auth`, `2. ☐ Billing`: Claude's multi-select questions, Pi extensions' forms) is
//! not a prompt: a number only ticks a box there, and the form is sent from another row or tab. The phone shows
//! such a form as the screen with keys to press instead.

/// 认出的提示。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Prompt {
    pub question: String,
    /// 问题上面的说明，例如要运行的命令或要改的文件。
    pub detail: String,
    pub options: Vec<String>,
    /// 选每个选项要按的键（画面上的编号）。聊天模式下的问题按编号回答，没有键。
    pub keys: Vec<String>,
    /// A form in chat mode, instead of options ([`duolo_core::Command::AnswerForm`]).
    pub questions: Vec<duolo_core::Question>,
}

/// 选项之间最多隔几行不是选项的：选项下面的说明、折行、分隔线（Claude 问用户问题时每个选项下面有一行说明，
/// 最后一个"Chat about this"前面还有一条分隔线）。
const MAX_GAP: usize = 3;

/// 从画面文字里找最下面的一组带编号的选项：至少两个，从 1 开始；`1.` 写法要连续，单选框写法只要递增。
pub fn parse_prompt(screen: &str) -> Option<Prompt> {
    let lines: Vec<String> = screen.lines().map(clean).collect();
    let last = lines.iter().rposition(|l| option_of(l).is_some())?;
    let radio = option_of(&lines[last])?.radio;
    // 往上找编号更小的选项，中间允许隔几行说明、折行、分隔线；编号接不上（例如上面对话里的列表）就停。
    let mut picked = vec![last];
    let mut gap = 0;
    let mut i = last;
    while i > 0 {
        i -= 1;
        let below = option_of(&lines[picked[picked.len() - 1]])?.n;
        match option_of(&lines[i]) {
            Some(o) if o.radio == radio && (if radio { o.n < below } else { o.n + 1 == below }) => {
                picked.push(i);
                gap = 0;
            }
            Some(_) => break,
            None => {
                gap += 1;
                if gap > MAX_GAP {
                    break;
                }
            }
        }
    }
    picked.reverse();
    let first = picked[0];
    let options: Vec<Choice> = picked.iter().filter_map(|&i| option_of(&lines[i])).collect();
    // A list waiting for a choice has a cursor on one of its options (or is drawn as radio buttons); a plain numbered
    // list, such as Gemini CLI's startup tips, is not a prompt.
    if options.len() < 2 || options[0].n != 1 || !options.iter().any(|o| o.marked || o.radio) {
        return None;
    }
    // A number only ticks a box: one key cannot answer a multi-select form.
    if options.iter().any(|o| is_checkbox(&o.text)) {
        return None;
    }
    // 按键说明（`←/→ widen scope`、`↑/↓ Navigate`）不是问题。
    let above: Vec<&str> =
        lines[..first].iter().map(String::as_str).map(|l| if is_key_hint(l) { "" } else { l }).collect();
    let q = above.iter().rposition(|l| !l.is_empty())?;
    let question = above[q].to_string();
    // 问题上面的一段是说明：跳过紧挨着问题的空行，取到再往上的空行为止。
    let end = above[..q].iter().rposition(|l| !l.is_empty()).map_or(0, |i| i + 1);
    let start = above[..end].iter().rposition(|l| l.is_empty()).map_or(0, |i| i + 1);
    let detail = above[start..end].join("\n");
    let keys = options.iter().map(|o| o.n.to_string()).collect();
    let options = options.into_iter().map(|o| o.text).collect();
    Some(Prompt { question, detail, options, keys, questions: Vec::new() })
}

/// 一个带编号的选项。
struct Choice {
    n: usize,
    text: String,
    /// 单选框写法（`1 (○) …`）。
    radio: bool,
    /// The cursor is on it (`❯ 1. Yes`).
    marked: bool,
}

/// The option starts with a checkbox, ticked or not: `[ ]`, `[x]`, `[✓]`, `☐`, `☑`, `◻`…
fn is_checkbox(text: &str) -> bool {
    let mut chars = text.chars();
    match chars.next() {
        // `[]`, or one mark between the brackets.
        Some('[') => match chars.next() {
            Some(']') => true,
            Some(_) => chars.next() == Some(']'),
            None => false,
        },
        Some(c) => "☐☑☒◻◼□■▢▣".contains(c),
        None => false,
    }
}

fn is_key_hint(line: &str) -> bool {
    // The last one is the box over ZCode's options.
    line.contains("←/→") || line.contains("↑/↓") || line.ends_with("type to search")
}

/// 画面上有一个正等着用户选的列表（光标停在某个选项上），例如第一次启动时选主题、确认信任目录。
/// 和 [`parse_prompt`] 不同，对话里普通的编号列表不算：要有两个以上带编号的选项，其中一个带着光标（常见的
/// 光标，或这个 Agent 声明的 `cursor`），不看选项的文字，所以哪种语言都认得。`choosing` 是它自己的写法（小写）。
pub fn is_choosing(screen: &str, spec: &duolo_agent::Screen) -> bool {
    let lines: Vec<String> = screen.lines().map(clean).collect();
    let declared = |line: &str| spec.cursor.iter().any(|c| !c.is_empty() && line.starts_with(c.as_str()));
    let cursor = |line: &str| line.starts_with(['❯', '›', '▸', '▶']) || declared(line);
    let options = lines.iter().filter(|l| option_of(l).is_some()).count();
    let marked = lines.iter().any(|l| cursor(l) && option_of(l).is_some());
    (options >= 2 && marked) || lines.iter().any(|l| spec.choosing.iter().any(|m| l.to_lowercase().contains(m)))
}

/// The words this agent shows while it waits for the user to choose (its `choosing`) are on the bottom of the
/// screen, where its dialogs are (`rows`): an Enter there would choose for the user.
pub fn shows_choosing_words(screen: &str, spec: &duolo_agent::Screen, rows: usize) -> bool {
    let lines: Vec<&str> = screen.lines().collect();
    let bottom = &lines[lines.len().saturating_sub(rows)..];
    bottom.iter().any(|l| {
        let l = clean(l).to_lowercase();
        spec.choosing.iter().any(|m| !m.is_empty() && l.contains(m.as_str()))
    })
}

/// The last group of numbered options on the screen has two or more options and one of `cursors` (marks an
/// agent declares) on one of them. The group goes up from the last option by its numbers (3, 2, 1), however many
/// lines of their text sit between them on a narrow terminal. False when it declares none.
pub fn shows_declared_choice(screen: &str, cursors: &[String]) -> bool {
    if cursors.iter().all(String::is_empty) {
        return false;
    }
    let lines: Vec<String> = screen.lines().map(clean).collect();
    let Some((last, choice)) = lines.iter().enumerate().rev().find_map(|(i, l)| option_of(l).map(|c| (i, c))) else {
        return false;
    };
    let mut group = vec![last];
    let mut expect = choice.n;
    for (i, line) in lines[..last].iter().enumerate().rev() {
        if expect <= 1 {
            break;
        }
        match option_of(line) {
            Some(choice) if choice.n + 1 == expect => {
                group.push(i);
                expect = choice.n;
            }
            // Another list: the group ends here.
            Some(_) => break,
            None => {}
        }
    }
    let marked = |line: &str| cursors.iter().any(|c| !c.is_empty() && line.starts_with(c.as_str()));
    group.len() >= 2 && group.iter().any(|&i| marked(&lines[i]))
}

/// 去掉框线（包括 Claude Code 2.1 框住命令的虚线）和首尾空白。
fn clean(line: &str) -> String {
    line.trim_matches(|c: char| c.is_whitespace() || "│┃╭╮╰╯─━┌┐└┘|╌┄┈║╔╗╚╝═".contains(c)).to_string()
}

/// `❯ 1. Yes` / `2. No` / `3 (●) Yes, proceed` / `▸ 1. Allow once` (Hermes) / `▶ 1. Approve once` (Kimi) /
/// `● 1. Allow once` (Gemini CLI) / `→ 1. Allow once` (ZCode): the number and the text.
fn option_of(line: &str) -> Option<Choice> {
    let marked = line.starts_with(['❯', '>', '›', '▸', '▶', '●', '→']);
    let line = line.trim_start_matches(['❯', '>', '›', '▸', '▶', '●', '→', ' ']);
    let digits = line.find(|c: char| !c.is_ascii_digit())?;
    let n: usize = line[..digits].parse().ok()?;
    let rest = &line[digits..];
    let (text, radio) = match rest.strip_prefix(". ") {
        Some(text) => (text, false),
        None => {
            let rest = rest.strip_prefix(' ')?.trim_start();
            let mark = ["(○)", "(●)", "(◉)", "( )", "(x)"].iter().find(|m| rest.starts_with(**m))?;
            (&rest[mark.len()..], true)
        }
    };
    let text = text.trim();
    (n > 0 && n < 10 && !text.is_empty()).then(|| Choice { n, text: text.to_string(), radio, marked })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn claude_permission_box() {
        let screen = "\
⏺ I'll run the tests.

╭──────────────────────────────────────────╮
│ Bash command                             │
│                                          │
│   pnpm test --filter orders              │
│   Run order tests                        │
│                                          │
│ Do you want to proceed?                  │
│ ❯ 1. Yes                                 │
│   2. Yes, and don't ask again for pnpm   │
│   3. No, and tell Claude what to do      │
│      differently (esc)                   │
╰──────────────────────────────────────────╯
";
        let p = parse_prompt(screen).unwrap();
        assert_eq!(p.question, "Do you want to proceed?");
        assert_eq!(p.detail, "pnpm test --filter orders\nRun order tests");
        assert_eq!(p.options, ["Yes", "Yes, and don't ask again for pnpm", "No, and tell Claude what to do"]);
        assert_eq!(p.keys, ["1", "2", "3"]);
    }

    /// Claude Code 2.1 问用户问题（AskUserQuestion）：选项下面有说明，最后一个前面隔着分隔线。
    #[test]
    fn claude_question_with_descriptions() {
        let screen = "\
❯ Pick a deployment target
────────────────────────────────────────
 ☐ Deploy target
Which deployment target do you prefer?
❯ 1. Staging
     Deploy to the staging cluster first.
  2. Production
     Deploy straight to production.
  3. Local only
     Just run it locally.
  4. Type something.
────────────────────────────────────────
  5. Chat about this
Enter to select · ↑/↓ to navigate · Esc to cancel
";
        let p = parse_prompt(screen).unwrap();
        assert_eq!(p.question, "Which deployment target do you prefer?");
        assert_eq!(p.detail, "☐ Deploy target");
        assert_eq!(p.options, ["Staging", "Production", "Local only", "Type something.", "Chat about this"]);
        assert_eq!(p.keys, ["1", "2", "3", "4", "5"]);
    }

    /// Claude Code 2.1 的授权框：命令夹在虚线里，第三个选项很长。
    #[test]
    fn claude_permission_box_2_1() {
        let screen = "\
 Bash command
 Write \"hi\" to the probe file in /tmp
╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌
 echo hi > /tmp/probe.txt
╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌
 Do you want to proceed?
 ❯ 1. Yes
   2. Yes, and always allow access to /tmp from this project
   3. Yes, and switch to auto mode · auto mode handles these
      prompts for you
   4. No

 Esc to cancel · Tab to amend
";
        let p = parse_prompt(screen).unwrap();
        assert_eq!(p.question, "Do you want to proceed?");
        assert_eq!(p.detail, "echo hi > /tmp/probe.txt", "虚线是框，不是要运行的命令");
        assert_eq!(p.options.len(), 4);
        assert_eq!(p.options[3], "No");
        assert_eq!(p.keys, ["1", "2", "3", "4"]);
    }

    /// 对话里的编号列表和下面的确认框连不起来：只要确认框的。
    #[test]
    fn a_list_above_is_not_part_of_the_box() {
        let screen = "Plan:\n1. Read\n2. Write\n\nDo you want to proceed?\n❯ 1. Yes\n  2. No\n";
        let p = parse_prompt(screen).unwrap();
        assert_eq!(p.options, ["Yes", "No"]);
        assert_eq!(p.question, "Do you want to proceed?");
    }

    #[test]
    fn radio_options_keep_their_numbers() {
        let screen = "\
  ┃  ›  Fetch HTTP status line from example.com
  ┃  │ curl -sI https://example.com | head -1
  ┃  ←/→ widen/narrow scope · e edit pattern
  ┃
  ┃  1 (○) Always allow: curl -sI
  ┃  3 (●) Yes, proceed
  ┃  4 (○) No, reject (type to add feedback)
  ┃  5 (○) Never allow: curl -sI
  ┃    (○) Yes, and don't ask again for anything (always-approve mode)
  ┃
  1/5:select  │  Tab:next option
";
        let p = parse_prompt(screen).unwrap();
        assert_eq!(p.question, "curl -sI https://example.com | head -1");
        assert_eq!(p.detail, "›  Fetch HTTP status line from example.com");
        assert_eq!(p.options[1], "Yes, proceed");
        assert_eq!(p.keys, ["1", "3", "4", "5"], "按画面上的编号，没有编号的那个选不了");
        assert!(parse_prompt("1. a\n3. b\n").is_none(), "1. 写法要连续");
    }

    fn spec(choosing: &[&str], cursor: &[&str]) -> duolo_agent::Screen {
        let words = |list: &[&str]| list.iter().map(|s| s.to_string()).collect();
        duolo_agent::Screen { choosing: words(choosing), cursor: words(cursor), ..Default::default() }
    }

    /// A dialog in the agent's own words at the bottom (Gemini asking how to sign in again) waits for the user;
    /// the same words higher up, in the conversation, do not.
    #[test]
    fn choosing_words_at_the_bottom() {
        let gemini = spec(&["how would you like to authenticate"], &[]);
        let dialog = "> fix it\n\n How would you like to authenticate for this project?\n Login with Google\n";
        assert!(shows_choosing_words(dialog, &gemini, 14));
        let earlier = format!("How would you like to authenticate?{}\n> ", "\nline".repeat(20));
        assert!(!shows_choosing_words(&earlier, &gemini, 14));
        assert!(!shows_choosing_words(dialog, &spec(&[], &[]), 14));
    }

    #[test]
    fn choosing_is_not_a_plain_list() {
        let markers = spec(&["enter to confirm"], &[]);
        let none = spec(&[], &[]);
        assert!(is_choosing("Theme\n❯ 1. Dark\n  2. Light", &none));
        assert!(is_choosing("  ▶ Run this command?\n  ▶ 1. Approve once\n    2. Reject", &none));
        assert!(is_choosing("❯ No, exit\n  Yes\n Enter to confirm", &markers));
        assert!(!is_choosing("❯ No, exit\n  Yes\n Enter to confirm", &none));
        assert!(!is_choosing("Steps:\n1. Read\n2. Write\n> ", &markers));
        // A past message of the user's that starts with a number, not a list waiting for a choice.
        assert!(!is_choosing("❯ 1. fix the login loop\n● On it.", &none));
    }

    /// A cursor the agent declares (Gemini CLI's dot), with options in another language and no hint words.
    #[test]
    fn a_declared_cursor_marks_a_choice_in_any_language() {
        let gemini = spec(&["allow once"], &["●"]);
        assert!(is_choosing("应用这个修改吗？\n● 1. 允许一次\n  2. 本次会话都允许\n  3. 拒绝", &gemini));
        // On a narrow terminal the options and the hint under them wrap: the cursor is far from the bottom.
        let narrow = "应用这个修改吗？\n● 1. 允许\n     一次\n  2. 本次会话\n     都允许\n  3. 拒绝，\n     并说明\n\
                      用 ↑↓ 选择，\n回车确认";
        assert!(shows_declared_choice(narrow, &["●".to_string()]));
        // Even narrower: the first option alone wraps into six lines.
        let narrower = "应用这个\n修改吗？\n● 1. 允\n     许\n     一\n     次\n     吧\n     好\n  2. 拒\n     绝";
        assert!(shows_declared_choice(narrower, &["●".to_string()]));
        // The cursor on an earlier list, not the last one: not this choice.
        assert!(!shows_declared_choice("● 1. a\n  2. b\nsaid\n1. c\n2. d", &["●".to_string()]));
        // Without the declaration, a reply that starts with a numbered list is not a choice.
        assert!(!is_choosing("● 1. Read the code\n  2. Fix the loop", &spec(&[], &[])));
    }

    #[test]
    fn plain_list_is_not_a_prompt() {
        assert!(parse_prompt("Steps:\n1. Read the code\n").is_none());
        assert!(parse_prompt("2. second\n3. third\n").is_none(), "编号要从 1 开始");
        assert!(
            parse_prompt("Tips for getting started:\n1. Create GEMINI.md files\n2. /help\n").is_none(),
            "no cursor"
        );
        assert!(parse_prompt("nothing here").is_none());
    }

    /// A multi-select form: a number ticks a box, the form is sent from elsewhere. Seen with a Pi extension.
    #[test]
    fn checkbox_form_is_not_a_prompt() {
        let screen = "\
 Merge target
 The branch already has these changes.

 > 1. [ ] Switch branches
   2. [ ] Rebuild the release
   3. [ ] Merge the changes
   4. [✓] Just checking
   5. [ ] Type something
";
        assert!(parse_prompt(screen).is_none());
        let claude = "\
 ☐ Features
Which features do you want?
❯ 1. [ ] Auth
     Sign-in and sessions.
  2. [x] Billing
     Stripe checkout.
  3. [ ] Type something
────────────────────────────────────────
  4. Submit
";
        assert!(parse_prompt(claude).is_none());
        assert!(parse_prompt("Pick\n❯ 1. ☐ Red\n  2. ☑ Blue\n").is_none());
        // Brackets that are not a box stay part of the option.
        let p = parse_prompt("Run it?\n❯ 1. [npm] test\n  2. No\n").unwrap();
        assert_eq!(p.options, ["[npm] test", "No"]);
    }
}
