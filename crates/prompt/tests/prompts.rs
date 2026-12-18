#![allow(clippy::unwrap_used)]

use sysora_prompt::testing::{ScriptedTerminal, typed};
use sysora_prompt::{
    Capabilities, Choice, ColorSupport, Confirm, HIDDEN_LIMIT, Hidden, Input, Key, MultiSelect,
    PromptError, Prompter, Select, visible_width,
};

fn prompter(keys: Vec<Key>) -> Prompter<ScriptedTerminal> {
    Prompter::new(ScriptedTerminal::new(keys))
}

fn screen(prompter: &Prompter<ScriptedTerminal>) -> Vec<String> {
    prompter.terminal().screen().lines()
}

fn last_frame(prompter: &Prompter<ScriptedTerminal>) -> Vec<String> {
    prompter.terminal().frames().last().cloned().unwrap_or_default()
}

fn cadence() -> [Choice; 3] {
    [
        Choice::new("every 2 seconds").hint("fast"),
        Choice::new("every 10 seconds"),
        Choice::new("every 60 seconds"),
    ]
}

fn picked(keys: Vec<Key>, initial: usize) -> usize {
    let choices = cadence();
    prompter(keys).select(Select::new("How often?", &choices).initial(initial)).unwrap()
}

#[test]
fn a_select_shows_the_options_the_hints_and_the_help() {
    let choices = cadence();
    let mut session = prompter(vec![Key::Enter]);
    session.select(Select::new("How often?", &choices)).unwrap();
    assert_eq!(
        session.terminal().frames()[0],
        [
            "*  How often?",
            "|  (*) every 2 seconds   fast",
            "|  ( ) every 10 seconds",
            "|  ( ) every 60 seconds",
            "|  ^/v to move, enter to choose",
            "+",
        ]
    );
}

#[test]
fn a_select_leaves_the_question_and_the_answer_behind() {
    let choices = cadence();
    let mut session = prompter(vec![Key::Down, Key::Enter]);
    let index = session.select(Select::new("How often?", &choices)).unwrap();
    assert_eq!(index, 1);
    assert_eq!(screen(&session), ["o  How often?", "|  every 10 seconds", "|"]);
}

#[test]
fn a_select_moves_with_arrows_vim_keys_digits_home_and_end() {
    assert_eq!(picked(vec![Key::Down, Key::Down, Key::Enter], 0), 2);
    assert_eq!(picked(vec![Key::Char('j'), Key::Enter], 0), 1);
    assert_eq!(picked(vec![Key::Char('k'), Key::Enter], 2), 1);
    assert_eq!(picked(vec![Key::End, Key::Enter], 0), 2);
    assert_eq!(picked(vec![Key::Home, Key::Enter], 2), 0);
    assert_eq!(picked(vec![Key::Char('2'), Key::Enter], 0), 1);
    assert_eq!(picked(vec![Key::Char('9'), Key::Enter], 1), 1);
    assert_eq!(picked(vec![Key::Tab, Key::Enter], 0), 1);
    assert_eq!(picked(vec![Key::BackTab, Key::Enter], 1), 0);
}

#[test]
fn a_select_wraps_around_at_both_ends() {
    assert_eq!(picked(vec![Key::Up, Key::Enter], 0), 2);
    assert_eq!(picked(vec![Key::Down, Key::Enter], 2), 0);
}

#[test]
fn the_initial_choice_is_clamped_to_the_list() {
    assert_eq!(picked(vec![Key::Enter], 1), 1);
    assert_eq!(picked(vec![Key::Enter], 99), 2);
}

#[test]
fn cancelling_a_select_changes_nothing_and_says_so() {
    let choices = cadence();
    for key in [Key::Escape, Key::Ctrl('c')] {
        let mut session = prompter(vec![Key::Down, key]);
        let error = session.select(Select::new("How often?", &choices)).unwrap_err();
        assert!(matches!(error, PromptError::Cancelled));
        assert_eq!(screen(&session), ["x  How often?", "|  cancelled", "|"]);
    }
}

#[test]
fn a_closed_input_ends_the_prompt_with_an_error_and_a_tidy_screen() {
    let choices = cadence();
    let mut session = prompter(vec![Key::Down]);
    let error = session.select(Select::new("How often?", &choices)).unwrap_err();
    assert!(matches!(error, PromptError::EndOfInput));
    assert_eq!(screen(&session), ["x  How often?", "|  cancelled", "|"]);
}

#[test]
fn a_long_list_scrolls_and_counts_what_is_hidden() {
    let choices: Vec<Choice> =
        (1..=30).map(|number| Choice::new(format!("item {number}"))).collect();
    let mut keys = vec![Key::Down; 15];
    keys.push(Key::Enter);
    let terminal = ScriptedTerminal::new(keys).with_size(60, 12);
    let mut session = Prompter::new(terminal);
    let index = session.select(Select::new("Pick", &choices)).unwrap();
    assert_eq!(index, 15);
    let frame = last_frame(&session);
    assert_eq!(frame.len(), 9);
    assert_eq!(frame[1], "|  ^ 13 more");
    assert!(frame.contains(&"|  (*) item 16".to_owned()), "{frame:?}");
    assert_eq!(frame[6], "|  v 13 more");
}

#[test]
fn no_line_of_a_prompt_is_wider_than_the_terminal() {
    let choices = [
        Choice::new("a rather long label that does not fit").hint("and a long hint as well"),
        Choice::new("short"),
    ];
    let terminal = ScriptedTerminal::new([Key::Down, Key::Enter]).with_size(30, 24);
    let mut session = Prompter::new(terminal);
    session.select(Select::new("A title that is also quite long indeed", &choices)).unwrap();
    let frames = session.terminal().frames();
    assert_eq!(frames.len(), 2);
    assert_eq!(
        frames[0],
        [
            "*  A title that is also quite",
            "|  (*) a rather long label th",
            "|  ( ) short",
            "|  ^/v to move, enter to choo",
            "+",
        ]
    );
    for frame in frames {
        assert_eq!(frame.len(), 5, "{frame:?}");
        assert!(frame.iter().all(|line| visible_width(line) < 30), "{frame:?}");
    }
}

fn collectors() -> [Choice; 3] {
    [Choice::new("memory").checked(true), Choice::new("cpu").checked(true), Choice::new("disk")]
}

#[test]
fn a_multiselect_starts_from_the_checked_choices() {
    let choices = collectors();
    let mut session = prompter(vec![Key::Enter]);
    let selected = session.multiselect(MultiSelect::new("Collectors", &choices)).unwrap();
    assert_eq!(selected, [0, 1]);
    assert_eq!(
        session.terminal().frames()[0],
        [
            "*  Collectors",
            "|  > [x] memory",
            "|    [x] cpu",
            "|    [ ] disk",
            "|  space to toggle, a for all, enter to continue",
            "+",
        ]
    );
    assert_eq!(screen(&session), ["o  Collectors", "|  memory, cpu", "|"]);
}

#[test]
fn space_toggles_the_choice_under_the_cursor() {
    let choices = collectors();
    let mut session =
        prompter(vec![Key::Down, Key::Char(' '), Key::Down, Key::Char(' '), Key::Enter]);
    let selected = session.multiselect(MultiSelect::new("Collectors", &choices)).unwrap();
    assert_eq!(selected, [0, 2]);
}

#[test]
fn a_selects_everything_and_then_nothing() {
    let choices = collectors();
    let mut session = prompter(vec![Key::Char('a'), Key::Enter]);
    assert_eq!(session.multiselect(MultiSelect::new("C", &choices)).unwrap(), [0, 1, 2]);
    let mut session = prompter(vec![Key::Char('a'), Key::Char('a'), Key::Enter]);
    assert_eq!(session.multiselect(MultiSelect::new("C", &choices)).unwrap(), Vec::<usize>::new());
    assert_eq!(screen(&session), ["o  C", "|  none", "|"]);
}

#[test]
fn a_required_multiselect_refuses_an_empty_answer_and_says_why() {
    let choices = [Choice::new("one"), Choice::new("two")];
    let mut session = prompter(vec![Key::Enter, Key::Char(' '), Key::Enter]);
    let selected = session.multiselect(MultiSelect::new("Pick", &choices).required(true)).unwrap();
    assert_eq!(selected, [0]);
    let frames = session.terminal().frames();
    assert!(frames[1].iter().any(|line| line.contains("Select at least one option")), "{frames:?}");
    assert!(
        !frames[2].iter().any(|line| line.contains("Select at least one option")),
        "{frames:?}"
    );
}

#[test]
fn a_confirm_answers_with_keys_and_with_enter() {
    let ask = |keys: Vec<Key>, initial: bool| {
        prompter(keys).confirm(Confirm::new("Record?").initial(initial)).unwrap()
    };
    assert!(ask(vec![Key::Char('y')], false));
    assert!(!ask(vec![Key::Char('n')], true));
    assert!(ask(vec![Key::Enter], true));
    assert!(!ask(vec![Key::Enter], false));
    assert!(!ask(vec![Key::Left, Key::Enter], true));
    assert!(ask(vec![Key::Tab, Key::Enter], false));
}

#[test]
fn a_confirm_shows_both_answers_and_keeps_the_one_chosen() {
    let mut session = prompter(vec![Key::Char('n')]);
    session.confirm(Confirm::new("Record?")).unwrap();
    assert_eq!(session.terminal().frames()[0][1], "|  (*) Yes  /  ( ) No");
    assert_eq!(screen(&session), ["o  Record?", "|  No", "|"]);
}

fn answer(keys: Vec<Key>, initial: &str) -> String {
    prompter(keys).input(Input::new("Path").initial(initial)).unwrap()
}

#[test]
fn an_input_collects_the_typed_text() {
    let mut keys = typed("abc");
    keys.push(Key::Enter);
    assert_eq!(answer(keys, ""), "abc");
}

#[test]
fn an_input_edits_the_text_where_the_cursor_is() {
    let mut keys = vec![Key::Backspace, Key::Backspace];
    keys.extend(typed("p!"));
    keys.push(Key::Enter);
    assert_eq!(answer(keys, "hello"), "help!");

    let mut keys = vec![Key::Home];
    keys.extend(typed(">"));
    keys.extend([Key::End, Key::Char('<'), Key::Enter]);
    assert_eq!(answer(keys, "mid"), ">mid<");

    assert_eq!(answer(vec![Key::Home, Key::Delete, Key::Enter], "xyz"), "yz");
    assert_eq!(answer(vec![Key::Left, Key::Left, Key::Backspace, Key::Enter], "abcd"), "acd");
    assert_eq!(
        answer(vec![Key::Home, Key::Right, Key::Right, Key::Char('-'), Key::Enter], "abcd"),
        "ab-cd"
    );
}

#[test]
fn control_keys_delete_to_the_start_to_the_end_and_by_word() {
    assert_eq!(answer(vec![Key::Left, Key::Left, Key::Ctrl('u'), Key::Enter], "abcd"), "cd");
    assert_eq!(answer(vec![Key::Left, Key::Left, Key::Ctrl('k'), Key::Enter], "abcd"), "ab");
    assert_eq!(answer(vec![Key::Ctrl('w'), Key::Enter], "one two  three"), "one two  ");
    assert_eq!(
        answer(
            vec![Key::Ctrl('a'), Key::Char('x'), Key::Ctrl('e'), Key::Char('y'), Key::Enter],
            "m"
        ),
        "xmy"
    );
}

#[test]
fn an_input_handles_characters_that_take_more_than_one_byte() {
    let mut keys = typed("açaí 世");
    keys.extend([Key::Left, Key::Backspace, Key::Enter]);
    assert_eq!(answer(keys, ""), "açaí世");
}

#[test]
fn an_input_that_fails_validation_stays_open_and_explains() {
    let validate = |text: &str| {
        if text.starts_with('/') { Ok(()) } else { Err("The path must be absolute".to_owned()) }
    };
    let mut keys = typed("tmp");
    keys.extend([Key::Enter, Key::Home]);
    keys.extend(typed("/"));
    keys.push(Key::Enter);
    let mut session = prompter(keys);
    let text = session.input(Input::new("Where?").validate(&validate)).unwrap();
    assert_eq!(text, "/tmp");
    let frames = session.terminal().frames();
    assert!(
        frames
            .iter()
            .any(|frame| frame.iter().any(|line| line.contains("The path must be absolute")))
    );
    assert_eq!(screen(&session), ["o  Where?", "|  /tmp", "|"]);
}

#[test]
fn an_empty_answer_is_shown_as_such_and_the_placeholder_guides_the_user() {
    let mut session = prompter(vec![Key::Enter]);
    let text = session.input(Input::new("Name").placeholder("optional")).unwrap();
    assert_eq!(text, "");
    assert_eq!(session.terminal().frames()[0][1], "|  |optional");
    assert_eq!(screen(&session), ["o  Name", "|  (empty)", "|"]);
}

#[test]
fn colored_inputs_draw_the_cursor_as_a_reversed_cell() {
    let terminal = ScriptedTerminal::new(typed("ab")).with_capabilities(Capabilities::new(
        ColorSupport::Ansi16,
        true,
        false,
    ));
    let mut session = Prompter::new(terminal);
    let _ = session.input(Input::new("Name"));
    assert!(session.terminal().transcript().contains("\u{1b}[7m \u{1b}[0m"));
}

#[test]
fn messages_use_a_marker_per_kind_and_keep_the_rail() {
    let mut session = prompter(vec![]);
    session.intro("Setup").unwrap();
    session.info("Detected a host").unwrap();
    session.success("Saved").unwrap();
    session.warning("Careful").unwrap();
    session.failure("Broken").unwrap();
    session.outro("Done").unwrap();
    assert_eq!(
        screen(&session),
        [
            "+  Setup",
            "|",
            "i  Detected a host",
            "|",
            "o  Saved",
            "|",
            "!  Careful",
            "|",
            "x  Broken",
            "|",
            "+  Done",
        ]
    );
}

#[test]
fn a_cancelled_session_ends_with_its_own_line() {
    let mut session = prompter(vec![]);
    session.intro("Setup").unwrap();
    session.cancelled("Nothing was written").unwrap();
    assert_eq!(screen(&session), ["+  Setup", "|", "+  Nothing was written"]);
}

#[test]
fn long_messages_wrap_under_the_marker() {
    let terminal = ScriptedTerminal::new([]).with_size(30, 24);
    let mut session = Prompter::new(terminal);
    session.info("one two three four five six seven eight nine ten").unwrap();
    let lines = screen(&session);
    assert_eq!(lines, ["i  one two three four five", "|  six seven eight nine ten", "|"]);
    assert!(lines.iter().all(|line| visible_width(line) < 30), "{lines:?}");
}

#[test]
fn a_note_is_a_box_that_fits_its_longest_line() {
    let mut session = prompter(vec![]);
    session.note("Next steps", "sysora run\nsysora status --format json").unwrap();
    let inner = "sysora status --format json".len();
    assert_eq!(
        screen(&session),
        [
            format!("o  Next steps {}+", "-".repeat(inner + 1 - "Next steps".len())),
            format!("|{}|", " ".repeat(inner + 4)),
            format!("|  {:<inner$}  |", "sysora run"),
            "|  sysora status --format json  |".to_owned(),
            format!("|{}|", " ".repeat(inner + 4)),
            format!("+{}+", "-".repeat(inner + 4)),
        ]
    );
}

#[test]
fn a_note_wraps_to_a_narrow_terminal_and_stays_a_rectangle() {
    let terminal = ScriptedTerminal::new([]).with_size(34, 24);
    let mut session = Prompter::new(terminal);
    session
        .note("Title", "a line of text that is much longer than the terminal can show at once")
        .unwrap();
    let lines = screen(&session);
    assert!(lines.len() > 5, "{lines:?}");
    let widths: Vec<usize> = lines.iter().map(|line| visible_width(line)).collect();
    assert!(widths.iter().all(|width| *width == widths[0]), "{lines:?}");
    assert!(widths[0] < 34, "{lines:?}");
}

#[test]
fn unicode_terminals_get_box_drawing() {
    let terminal = ScriptedTerminal::new([]).with_capabilities(Capabilities::new(
        ColorSupport::None,
        true,
        false,
    ));
    let mut session = Prompter::new(terminal);
    session.note("Hi", "x").unwrap();
    assert_eq!(screen(&session), ["◇  Hi ─╮", "│      │", "│  x   │", "│      │", "├──────╯"]);
}

#[test]
fn a_task_returns_what_the_work_returns() {
    let mut session = prompter(vec![]);
    let value = session.task("Looking at this host", || 7 * 6).unwrap();
    assert_eq!(value, 42);
    assert_eq!(screen(&session), ["o  Looking at this host", "|"]);
}

#[test]
fn an_animated_task_turns_a_spinner_and_ends_on_the_same_screen() {
    let terminal = ScriptedTerminal::new([]).with_capabilities(Capabilities::new(
        ColorSupport::Ansi256,
        true,
        true,
    ));
    let mut session = Prompter::new(terminal);
    let value = session
        .task("Looking at this host", || {
            std::thread::sleep(std::time::Duration::from_millis(40));
            "done"
        })
        .unwrap();
    assert_eq!(value, "done");
    assert!(session.terminal().transcript().contains('⠋'));
    assert_eq!(screen(&session), ["◇  Looking at this host", "│"]);
}

#[test]
fn control_c_during_a_task_cancels_it_once_the_work_has_finished() {
    let terminal = ScriptedTerminal::new([Key::Ctrl('c')]).with_capabilities(Capabilities::new(
        ColorSupport::None,
        false,
        true,
    ));
    let mut session = Prompter::new(terminal);
    let error = session
        .task("Working", || std::thread::sleep(std::time::Duration::from_millis(20)))
        .unwrap_err();
    assert!(matches!(error, PromptError::Cancelled));
    assert_eq!(screen(&session), ["x  Working", "|  cancelled", "|"]);
}

#[test]
fn a_task_that_panics_is_reported_as_an_error() {
    let terminal = ScriptedTerminal::new([]).with_capabilities(Capabilities::new(
        ColorSupport::None,
        false,
        true,
    ));
    let mut session = Prompter::new(terminal);
    let error = session
        .task("Working", || -> u8 {
            panic!("the work failed");
        })
        .unwrap_err();
    assert!(matches!(error, PromptError::Io(_)));
}

fn rich(animation: bool) -> Capabilities {
    Capabilities::new(ColorSupport::TrueColor, true, animation)
}

#[test]
fn the_banner_is_the_logo_and_the_tagline() {
    let terminal = ScriptedTerminal::new([]).with_capabilities(rich(false));
    let mut session = Prompter::new(terminal);
    session.banner("Observe Linux hosts").unwrap();
    let lines = screen(&session);
    assert_eq!(lines.len(), 9, "{lines:?}");
    assert_eq!(lines[0], "");
    assert!(lines[1].starts_with("  ███████╗██╗   ██╗"));
    assert!(lines[6].starts_with("  ╚══════╝"));
    assert_eq!(lines[8], "  Observe Linux hosts");
    assert!(session.terminal().transcript().contains("\u{1b}[1;38;2;"));
}

#[test]
fn an_animated_banner_settles_on_the_same_picture_as_a_static_one() {
    let animated = ScriptedTerminal::new([]).with_capabilities(rich(true));
    let mut first = Prompter::new(animated);
    first.banner("Observe Linux hosts").unwrap();
    let still = ScriptedTerminal::new([]).with_capabilities(rich(false));
    let mut second = Prompter::new(still);
    second.banner("Observe Linux hosts").unwrap();
    assert_eq!(screen(&first), screen(&second));
    assert!(first.terminal().transcript().len() > second.terminal().transcript().len());
}

#[test]
fn a_key_press_skips_the_banner_animation_and_is_not_kept() {
    let terminal = ScriptedTerminal::new([Key::Enter]).with_capabilities(rich(true));
    let mut session = Prompter::new(terminal);
    session.banner("Observe Linux hosts").unwrap();
    assert_eq!(session.terminal().unread_keys(), 0);
    assert_eq!(screen(&session).len(), 9);
}

#[test]
fn control_c_during_the_banner_cancels_the_session() {
    let terminal = ScriptedTerminal::new([Key::Ctrl('c')]).with_capabilities(rich(true));
    let mut session = Prompter::new(terminal);
    let error = session.banner("Observe Linux hosts").unwrap_err();
    assert!(matches!(error, PromptError::Cancelled));
}

#[test]
fn a_terminal_without_unicode_or_width_gets_a_one_line_title() {
    let mut session = prompter(vec![]);
    session.banner("Observe Linux hosts").unwrap();
    assert_eq!(screen(&session), ["", "  SYSORA  Observe Linux hosts"]);
    let narrow = ScriptedTerminal::new([]).with_capabilities(rich(true)).with_size(40, 24);
    let mut session = Prompter::new(narrow);
    session.banner("Observe Linux hosts").unwrap();
    assert_eq!(screen(&session), ["", "  SYSORA  Observe Linux hosts"]);
}

#[test]
fn plain_terminals_receive_no_escape_sequences_except_the_cursor_movement_of_redraws() {
    let choices = cadence();
    let mut session = prompter(vec![Key::Down, Key::Enter]);
    session.select(Select::new("How often?", &choices)).unwrap();
    let transcript = session.terminal().transcript().to_owned();
    assert!(!transcript.contains("\u{1b}[1m"));
    assert!(!transcript.contains("\u{1b}[38"));
    assert!(transcript.contains("\u{1b}[J"));
}

#[test]
fn a_prompter_can_borrow_its_terminal() {
    let mut terminal = ScriptedTerminal::new([Key::Enter]);
    {
        let mut session = Prompter::new(&mut terminal);
        session.confirm(Confirm::new("Go?")).unwrap();
    }
    assert_eq!(terminal.screen().lines(), ["o  Go?", "|  Yes", "|"]);
}

fn never_drawn(session: &Prompter<ScriptedTerminal>, hidden: &str) {
    let terminal = session.terminal();
    assert!(!terminal.transcript().contains(hidden), "the transcript shows the text");
    assert!(!terminal.screen().text().contains(hidden), "the screen shows the text");
    for frame in terminal.frames() {
        assert!(!frame.join("\n").contains(hidden), "a frame shows the text");
    }
}

#[test]
fn a_hidden_input_returns_the_text_and_never_draws_it() {
    let mut keys = typed("sk-test-0123456789");
    keys.push(Key::Enter);
    let mut session = prompter(keys);
    let text = session.hidden(Hidden::new("API key")).unwrap();
    assert_eq!(text.as_str(), "sk-test-0123456789");
    never_drawn(&session, "0123456789");
    never_drawn(&session, "sk-test");
    assert_eq!(screen(&session), ["o  API key", "|  (hidden)", "|"]);
}

#[test]
fn a_hidden_input_counts_what_was_typed_without_showing_it() {
    let mut keys = typed("abc");
    keys.push(Key::Enter);
    let mut session = prompter(keys);
    session.hidden(Hidden::new("API key")).unwrap();
    let frames = session.terminal().frames();
    assert_eq!(frames[0], ["*  API key", "|  hidden, nothing typed", "|  enter to confirm", "+"]);
    assert!(frames.iter().any(|frame| frame[1] == "|  hidden, 1 character"));
    assert!(frames.iter().any(|frame| frame[1] == "|  hidden, 3 characters"));
}

#[test]
fn a_hidden_input_edits_with_backspace_and_clears_with_control_keys() {
    let mut keys = typed("abcX");
    keys.extend([Key::Backspace]);
    keys.extend(typed("d"));
    keys.push(Key::Enter);
    assert_eq!(prompter(keys).hidden(Hidden::new("Key")).unwrap().as_str(), "abcd");

    let mut keys = typed("wrong");
    keys.push(Key::Ctrl('u'));
    keys.extend(typed("right"));
    keys.push(Key::Enter);
    assert_eq!(prompter(keys).hidden(Hidden::new("Key")).unwrap().as_str(), "right");

    let mut keys = typed("wrong");
    keys.push(Key::Ctrl('w'));
    keys.extend(typed("right"));
    keys.push(Key::Enter);
    assert_eq!(prompter(keys).hidden(Hidden::new("Key")).unwrap().as_str(), "right");

    let keys = vec![Key::Backspace, Key::Backspace, Key::Char('k'), Key::Enter];
    assert_eq!(prompter(keys).hidden(Hidden::new("Key")).unwrap().as_str(), "k");
}

#[test]
fn a_hidden_input_ignores_movement_keys() {
    let mut keys = typed("ab");
    keys.extend([Key::Left, Key::Home, Key::Up, Key::Tab, Key::Delete]);
    keys.extend(typed("c"));
    keys.push(Key::Enter);
    assert_eq!(prompter(keys).hidden(Hidden::new("Key")).unwrap().as_str(), "abc");
}

#[test]
fn a_hidden_input_that_fails_validation_stays_open_without_echoing_the_text() {
    let validate = |text: &str| {
        if text.len() >= 8 { Ok(()) } else { Err("The key is too short".to_owned()) }
    };
    let mut keys = typed("abc123");
    keys.push(Key::Enter);
    keys.extend(typed("-and-more"));
    keys.push(Key::Enter);
    let mut session = prompter(keys);
    let text = session.hidden(Hidden::new("Key").validate(&validate)).unwrap();
    assert_eq!(text.as_str(), "abc123-and-more");
    assert!(
        session
            .terminal()
            .frames()
            .iter()
            .any(|frame| frame.iter().any(|line| line.contains("The key is too short")))
    );
    never_drawn(&session, "abc123");
}

#[test]
fn a_hidden_input_stops_at_its_limit_and_says_so() {
    let mut keys = vec![Key::Char('a'); HIDDEN_LIMIT];
    keys.extend([Key::Char('b'), Key::Backspace, Key::Enter]);
    let mut session = prompter(keys);
    let text = session.hidden(Hidden::new("Key")).unwrap();
    assert_eq!(text.len(), HIDDEN_LIMIT - 1);
    assert!(text.chars().all(|character| character == 'a'));
    let said = format!("At most {HIDDEN_LIMIT} characters");
    assert!(
        session.terminal().frames().iter().any(|frame| frame.iter().any(|l| l.contains(&said)))
    );
}

#[test]
fn a_hidden_input_that_is_cancelled_shows_nothing_of_the_text() {
    let mut keys = typed("sk-cancel-9876543210");
    keys.push(Key::Escape);
    let mut session = prompter(keys);
    let error = session.hidden(Hidden::new("API key")).unwrap_err();
    assert!(matches!(error, PromptError::Cancelled));
    never_drawn(&session, "9876543210");
    assert_eq!(screen(&session), ["x  API key", "|  cancelled", "|"]);
}

#[test]
fn a_hidden_input_whose_input_ends_shows_nothing_of_the_text() {
    let mut session = prompter(typed("sk-eof-5555555555"));
    let error = session.hidden(Hidden::new("API key")).unwrap_err();
    assert!(matches!(error, PromptError::EndOfInput));
    never_drawn(&session, "5555555555");
}

#[test]
fn a_hidden_input_never_draws_random_text() {
    let mut state = 0x9e37_79b9_7f4a_7c15_u64;
    let mut next = move || {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        state
    };
    let alphabet: Vec<char> = "QWXZ0123456789-_.".chars().collect();
    for _ in 0..60 {
        let length = 12 + usize::try_from(next() % 40).unwrap();
        let text: String = (0..length)
            .map(|_| {
                alphabet[usize::try_from(next() % u64::try_from(alphabet.len()).unwrap()).unwrap()]
            })
            .collect();
        let mut keys = typed(&text);
        keys.push(Key::Enter);
        let mut session = prompter(keys);
        let answered = session.hidden(Hidden::new("Key")).unwrap();
        assert_eq!(answered.as_str(), text);
        never_drawn(&session, &text);
        never_drawn(&session, &text[..8]);
    }
}

#[test]
fn the_debug_of_a_hidden_prompt_shows_only_its_title() {
    let validate = |_: &str| Ok(());
    let prompt = Hidden::new("API key").validate(&validate);
    assert_eq!(format!("{prompt:?}"), r#"Hidden { title: "API key", .. }"#);
}
