//! What the command line asks for.

use std::path::PathBuf;

#[derive(Debug, Eq, PartialEq)]
pub enum Command {
    /// Open the window, on the named page if one is given.
    Open(Option<String>),
    /// `appearance import <file.ron>`, without opening a window.
    ImportTheme(PathBuf),
    /// `appearance export <file.ron>`, without opening a window.
    ExportTheme(PathBuf),
}

pub fn parse(args: &[String]) -> Command {
    let mut words = args.iter().map(String::as_str);
    match (words.next(), words.next(), words.next()) {
        (Some("appearance"), Some("import"), Some(file)) => Command::ImportTheme(file.into()),
        (Some("appearance"), Some("export"), Some(file)) => Command::ExportTheme(file.into()),
        (Some("keyboard"), Some("shortcuts"), _) => {
            Command::Open(Some("keyboard-shortcuts".into()))
        }
        (page, ..) => Command::Open(page.map(str::to_owned)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parsed(line: &str) -> Command {
        let args: Vec<String> = line.split_whitespace().map(str::to_owned).collect();
        parse(&args)
    }

    #[test]
    fn upstream_spellings_reach_the_same_places() {
        assert_eq!(parsed(""), Command::Open(None));
        assert_eq!(parsed("sound"), Command::Open(Some("sound".into())));
        for line in ["keyboard shortcuts", "keyboard shortcuts custom"] {
            assert_eq!(
                parsed(line),
                Command::Open(Some("keyboard-shortcuts".into()))
            );
        }
        assert_eq!(
            parsed("appearance import a.ron"),
            Command::ImportTheme("a.ron".into())
        );
        assert_eq!(
            parsed("appearance export a.ron"),
            Command::ExportTheme("a.ron".into())
        );
        assert_eq!(
            parsed("appearance"),
            Command::Open(Some("appearance".into()))
        );
    }
}
