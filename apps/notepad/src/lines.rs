//! What can be done to whole lines or to the selected words: sorting, tidying, changing letters.

use crate::cells;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Tool {
    SortUp,
    SortDown,
    Reverse,
    Doubles,
    Blanks,
    Trim,
    Spaces,
    Tabs,
    Upper,
    Lower,
    Capitals,
}

pub const TOOLS: &[(Tool, &str)] = &[
    (Tool::SortUp, "Sort A to Z"),
    (Tool::SortDown, "Sort Z to A"),
    (Tool::Reverse, "Turn the order around"),
    (Tool::Doubles, "Remove double lines"),
    (Tool::Blanks, "Remove empty lines"),
    (Tool::Trim, "Remove spaces at the ends"),
    (Tool::Spaces, "Tabs to spaces"),
    (Tool::Tabs, "Spaces at the front to tabs"),
];

impl Tool {
    /// Works on whole lines, and without a selection on all of them.
    pub fn whole_lines(self) -> bool {
        !matches!(self, Tool::Upper | Tool::Lower | Tool::Capitals)
    }

    /// `tab`: how many cells one goes.
    pub fn apply(self, text: &str, tab: usize) -> String {
        match self {
            Tool::Upper => return text.to_uppercase(),
            Tool::Lower => return text.to_lowercase(),
            Tool::Capitals => return capitals(text),
            _ => {}
        }
        // the last line has no end, wherever it goes
        let mark = if text.contains("\r\n") { "\r\n" } else { "\n" };
        let last = text.ends_with('\n');
        let mut lines: Vec<&str> = text.split('\n').map(|l| l.strip_suffix('\r').unwrap_or(l)).collect();
        if last {
            lines.pop();
        }
        match self {
            Tool::SortUp | Tool::SortDown => {
                lines.sort_by_cached_key(|l| (l.to_lowercase(), *l));
                if self == Tool::SortDown {
                    lines.reverse();
                }
            }
            Tool::Reverse => lines.reverse(),
            Tool::Doubles => {
                let mut seen = std::collections::HashSet::new();
                lines.retain(|l| seen.insert(*l));
            }
            Tool::Blanks => lines.retain(|l| !l.trim().is_empty()),
            _ => {}
        }
        let changed = |line: &str| match self {
            Tool::Spaces if line.contains('\t') => {
                let mut cell = 0;
                let mut new = String::with_capacity(line.len() + tab);
                for c in line.chars() {
                    let wide = cells::width(c, cell, tab);
                    if c == '\t' {
                        new.extend(std::iter::repeat_n(' ', wide))
                    } else {
                        new.push(c)
                    }
                    cell += wide;
                }
                new
            }
            Tool::Tabs => {
                let rest = line.trim_start_matches([' ', '\t']);
                let cell = cells::cell_of(line, line.len() - rest.len(), tab);
                format!("{}{}{rest}", "\t".repeat(cell / tab), " ".repeat(cell % tab))
            }
            _ => line.to_string(),
        };
        let mut new = match self {
            Tool::Trim => lines.iter().map(|l| l.trim_end()).collect::<Vec<_>>().join(mark),
            Tool::Spaces | Tool::Tabs => lines.iter().map(|l| changed(l)).collect::<Vec<_>>().join(mark),
            _ => lines.join(mark),
        };
        if last && !lines.is_empty() {
            new.push_str(mark);
        }
        new
    }
}

fn capitals(text: &str) -> String {
    let mut inside = false;
    let mut new = String::with_capacity(text.len());
    for c in text.chars() {
        let letter = c.is_alphanumeric() || c == '\'' || c == '’';
        if letter && !inside {
            new.extend(c.to_uppercase())
        } else {
            new.extend(c.to_lowercase())
        }
        inside = letter;
    }
    new
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tools() {
        let is = |tool: Tool, text: &str, new: &str| assert_eq!(tool.apply(text, 4), new, "{tool:?}");
        is(Tool::SortUp, "b\r\nA\r\na\r\nC", "A\r\na\r\nb\r\nC");
        is(Tool::SortDown, "b\nA\nC\n", "C\nb\nA\n");
        is(Tool::Reverse, "1\n2\n3", "3\n2\n1");
        is(Tool::Doubles, "x\ny\nx\n\n", "x\ny\n\n");
        is(Tool::Blanks, "x\n \n\ny\n", "x\ny\n");
        is(Tool::Blanks, "\n\n", "");
        is(Tool::Trim, "x  \n\ty\t\n", "x\n\ty\n");
        is(Tool::Spaces, "a\tb\n\tc", "a   b\n    c");
        is(Tool::Tabs, "      a  b\nc", "\t  a  b\nc");
        is(Tool::Upper, "straße", "STRASSE");
        is(Tool::Capitals, "DON'T stop", "Don't Stop");
    }
}
