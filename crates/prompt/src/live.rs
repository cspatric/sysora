use crate::error::PromptError;
use crate::terminal::Terminal;

const ERASE_BELOW: &str = "\u{1b}[J";

#[derive(Debug, Default)]
pub(crate) struct LiveRegion {
    height: usize,
}

impl LiveRegion {
    pub(crate) fn render<T: Terminal + ?Sized>(
        &mut self,
        terminal: &mut T,
        lines: &[String],
    ) -> Result<(), PromptError> {
        let mut frame = self.rewind();
        frame.push_str(&lines.join("\n"));
        self.height = lines.len();
        terminal.write_str(&frame)?;
        terminal.flush()
    }

    pub(crate) fn finish<T: Terminal + ?Sized>(
        &mut self,
        terminal: &mut T,
        lines: &[String],
    ) -> Result<(), PromptError> {
        let mut frame = self.rewind();
        for line in lines {
            frame.push_str(line);
            frame.push('\n');
        }
        self.height = 0;
        terminal.write_str(&frame)?;
        terminal.flush()
    }

    fn rewind(&self) -> String {
        match self.height {
            0 => "\r".to_owned(),
            1 => format!("\r{ERASE_BELOW}"),
            height => format!("\r\u{1b}[{}A{ERASE_BELOW}", height - 1),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::LiveRegion;
    use crate::terminal::Terminal;
    use crate::testing::ScriptedTerminal;

    fn lines(items: &[&str]) -> Vec<String> {
        items.iter().map(|item| (*item).to_owned()).collect()
    }

    #[test]
    fn a_redraw_replaces_the_previous_frame() {
        let mut terminal = ScriptedTerminal::new([]);
        let mut region = LiveRegion::default();
        region.render(&mut terminal, &lines(&["first", "frame", "here"])).unwrap();
        region.render(&mut terminal, &lines(&["second"])).unwrap();
        assert_eq!(terminal.screen().lines(), ["second"]);
    }

    #[test]
    fn a_taller_frame_grows_downwards_without_leaving_the_old_one() {
        let mut terminal = ScriptedTerminal::new([]);
        let mut region = LiveRegion::default();
        region.render(&mut terminal, &lines(&["a"])).unwrap();
        region.render(&mut terminal, &lines(&["b", "c", "d"])).unwrap();
        assert_eq!(terminal.screen().lines(), ["b", "c", "d"]);
    }

    #[test]
    fn finishing_leaves_the_final_lines_and_moves_below_them() {
        let mut terminal = ScriptedTerminal::new([]);
        let mut region = LiveRegion::default();
        region.render(&mut terminal, &lines(&["working", "..."])).unwrap();
        region.finish(&mut terminal, &lines(&["done"])).unwrap();
        terminal.write_str("after").unwrap();
        assert_eq!(terminal.screen().lines(), ["done", "after"]);
    }

    #[test]
    fn output_before_a_region_is_not_touched() {
        let mut terminal = ScriptedTerminal::new([]);
        terminal.write_str("before\n").unwrap();
        let mut region = LiveRegion::default();
        region.render(&mut terminal, &lines(&["x", "y"])).unwrap();
        region.render(&mut terminal, &lines(&["z"])).unwrap();
        region.finish(&mut terminal, &lines(&["end"])).unwrap();
        assert_eq!(terminal.screen().lines(), ["before", "end"]);
    }
}
