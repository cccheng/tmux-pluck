mod action;
mod editor;
mod labels;
mod pattern;
mod popup;
mod scan;
mod selection;
mod shell;
mod style;
mod target;
mod tmux;

use std::env;
use tmux::Request;

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

const USAGE: &str = "usage: tmux-pluck start [--client TTY] [--pane ID] \
                     [--patterns NAME,...] [--action COMMAND]";

#[derive(Debug, Default)]
struct Options {
    client: Option<String>,
    pane: Option<String>,
    request: Request,
}

impl Options {
    fn parse(mut args: impl Iterator<Item = String>) -> Result<Self> {
        let mut options = Self::default();
        while let Some(name) = args.next() {
            let slot = match name.as_str() {
                "--client" => &mut options.client,
                "--pane" => &mut options.pane,
                "--patterns" => &mut options.request.patterns,
                "--action" => &mut options.request.action,
                _ => return Err(USAGE.into()),
            };
            // A key binding can expand a format to an empty value.
            *slot = Some(args.next().ok_or(USAGE)?).filter(|value| !value.is_empty());
        }
        Ok(options)
    }
}

fn start(options: &Options) -> Result<()> {
    let view = tmux::view(options.client.as_deref(), options.pane.as_deref())?;
    let result = tmux::popup(&view, &options.request);
    if let Err(error) = &result {
        tmux::tell(&view.tty, &error.to_string());
    }
    Ok(())
}

fn popup() {
    let get = |name: &str| env::var(name).ok().filter(|value| !value.is_empty());
    let tty = get("PLUCK_TTY").unwrap_or_default();
    let pane = get("PLUCK_PANE").unwrap_or_default();
    let request = Request {
        patterns: get("PLUCK_PATTERNS"),
        action: get("PLUCK_ACTION"),
    };
    match popup::run(&tty, &pane, &request) {
        Ok(Some(message)) => tmux::tell(&tty, &message),
        Ok(None) => {}
        Err(error) => tmux::tell(&tty, &error.to_string()),
    }
}

fn main() {
    let mut args = env::args().skip(1);
    let result = match args.next().as_deref() {
        Some("--version") => {
            println!("tmux-pluck {}", env!("CARGO_PKG_VERSION"));
            Ok(())
        }
        // run-shell covers the pane with the output of a failed command, so
        // a known client gets a message in the status line instead.
        Some("start") => Options::parse(args).and_then(|options| {
            start(&options).or_else(|error| match &options.client {
                Some(client) => {
                    tmux::tell(client, &error.to_string());
                    Ok(())
                }
                None => Err(error),
            })
        }),
        Some("popup") => {
            popup();
            Ok(())
        }
        _ => Err(USAGE.into()),
    };
    if let Err(error) = result {
        eprintln!("tmux-pluck: {error}");
        std::process::exit(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(args: &[&str]) -> Result<Options> {
        Options::parse(args.iter().map(|arg| (*arg).to_owned()))
    }

    #[test]
    fn options_need_values_but_an_empty_value_is_the_default() {
        let options = parse(&["--pane", "", "--patterns", "url", "--action", "cat >x"]).unwrap();
        assert!(options.pane.is_none() && options.client.is_none());
        assert_eq!(options.request.patterns.as_deref(), Some("url"));
        assert_eq!(options.request.action.as_deref(), Some("cat >x"));
        assert!(parse(&["--pane"]).is_err());
        assert!(parse(&["url"]).is_err());
    }
}
