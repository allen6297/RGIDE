//! Command-line startup: `rgide [PATH]`.

use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Launch {
    pub folder: Option<PathBuf>,
    pub file: Option<PathBuf>,
}

pub fn parse_args<I, S>(args: I) -> Launch
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    let mut folder = None;
    let mut file = None;
    for arg in args {
        let arg = arg.as_ref();
        if arg.starts_with('-') {
            continue;
        }
        let path = PathBuf::from(arg);
        if path.is_dir() {
            folder = Some(path);
        } else if path.is_file() {
            file = Some(path.clone());
            folder = path.parent().map(Path::to_path_buf);
        } else if arg.ends_with(".rg") {
            file = Some(path.clone());
            folder = path.parent().map(Path::to_path_buf);
        } else {
            folder = Some(path);
        }
        break;
    }
    Launch { folder, file }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_missing_file_as_rg_path() {
        let launch = parse_args(["examples/hello/main.rg"]);
        assert_eq!(launch.file, Some(PathBuf::from("examples/hello/main.rg")));
        assert_eq!(launch.folder, Some(PathBuf::from("examples/hello")));
    }
}
