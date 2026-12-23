# sysora-prompt

Interactive terminal prompts for the Sysora command line: a single choice, several choices, a yes or no question, a line of text and a line of hidden text, with colors, a spinner and an animated banner.

The crate adds no terminal library to the build. It puts the terminal in a no-echo mode with `rustix`, decodes the keys itself and draws with ANSI escape sequences. Every prompt talks to the `Terminal` trait, and `testing::ScriptedTerminal` replays keys and draws the escape sequences on a virtual screen. The interactive paths are therefore tested without a terminal, and the tests read what the user would see.

```rust
use sysora_prompt::testing::ScriptedTerminal;
use sysora_prompt::{Choice, Key, Prompter, Select};

let terminal = ScriptedTerminal::new([Key::Down, Key::Enter]);
let mut prompter = Prompter::new(terminal);
let choices = [Choice::new("every 2 seconds"), Choice::new("every 10 seconds")];
let picked = prompter.select(Select::new("How often?", &choices)).unwrap();
assert_eq!(picked, 1);
assert_eq!(
    prompter.terminal().screen().lines(),
    ["o  How often?", "|  every 10 seconds", "|"]
);
```

## What it offers

| Piece | Purpose |
| --- | --- |
| `Prompter` | Draws the session: `intro`, `outro`, `cancelled`, the messages `info`, `success`, `warning` and `failure`, the boxed `note`, the prompts and `task`. |
| `Select`, `MultiSelect`, `Confirm`, `Input` | The prompts. `Input` takes a validator that can refuse the text and say why. |
| `Hidden` | A line of text that is never drawn, for a pasted key. It shows only how many characters were typed, settles as `(hidden)` and returns the text as `Zeroizing<String>`. It holds at most `HIDDEN_LIMIT` characters, keeps the characters in a buffer that is zeroed when it is edited or dropped, and its validator must not repeat the text in its message. |
| `Prompter::task` | Runs a closure on a worker thread while a spinner turns, and returns its result. |
| `Prompter::banner` | The logo, revealed row by row with a light that sweeps across it. A key press skips the animation. |
| `SystemTerminal` | The real terminal on standard input and output. |
| `testing::ScriptedTerminal`, `testing::Screen` | A terminal for tests. |

A prompt that the user cancels with Esc or Ctrl-C returns `PromptError::Cancelled`, and nothing has been decided. A closed input returns `PromptError::EndOfInput`. The crate installs no signal handlers: an application that wants `SIGTERM` or `SIGHUP` to end a prompt registers its own flag and gives it to `SystemTerminal::with_interrupt`, and the prompt then returns `PromptError::Interrupted`. In each case the terminal is restored when the `SystemTerminal` is dropped.

## Keys

| Prompt | Keys |
| --- | --- |
| Select | Up and Down, `k` and `j`, Tab, Home and End, `g` and `G`, the digits `1` to `9`, Enter |
| Multi select | The same movement, Space to toggle, `a` for all or none, Enter |
| Confirm | `y`, `n`, Left, Right and Tab to switch, Enter |
| Input | Left, Right, Home, End, Backspace, Delete, Ctrl-A, Ctrl-E, Ctrl-B, Ctrl-F, Ctrl-U, Ctrl-K, Ctrl-W, Enter |
| Hidden | Backspace, Ctrl-U or Ctrl-W to clear, Enter |

## What the terminal can show

`Capabilities::detect` reads the environment once.

| Setting | How it is decided |
| --- | --- |
| Color | None when the output is not a terminal, when `TERM` is missing or `dumb`, or when `NO_COLOR` is set and not empty. Otherwise true color when `COLORTERM` says `truecolor` or `24bit`, 256 colors when `TERM` names `256color`, and 16 colors in every other case. Colors are reduced to the palette that is available. |
| Symbols | Unicode box drawing when `LC_ALL`, `LC_CTYPE` or `LANG` names UTF-8, in that order of precedence, and ASCII otherwise. |
| Animation | Off when the output is not a terminal, when `TERM` is `dumb`, when `CI` or `SYSORA_NO_ANIMATION` is set, and when the caller turns it off. |

## Limits

- Linux only. The crate uses `termios` and `poll` through `rustix` and contains no `unsafe` code.
- Character widths come from a short table of wide and combining ranges, not from the full Unicode database. A rare symbol can be misjudged by a column.
- The size of the terminal is read at each redraw, so a resize shows up with the next key or frame. There is no mouse support and no bracketed paste.
- A prompt is drawn inside the height of the window. A list longer than the window scrolls, and the lines above and below are counted.
