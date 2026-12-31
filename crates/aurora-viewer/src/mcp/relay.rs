//! `aurora-viewer --mcp-stdio`: what an AI assistant starts to reach a
//! viewer, now or later. It reads and writes the pipes it was given and
//! nothing else: no window, no log, no settings. It lists the tools without a
//! viewer: it is the same program, with the same list.

use std::io::{IsTerminal, stdin, stdout};

pub fn relay(account: Option<&str>) -> anyhow::Result<()> {
    // The published viewer is a Windows program without a console: an
    // assistant gives it pipes, which work; a console it was typed in does
    // not reach it. On the systems where it would, it says what it is for.
    if stdin().is_terminal() {
        eprintln!("{}", aurora_i18n::tr!("cli-mcp-stdio-terminal"));
        anyhow::bail!("--mcp-stdio is started by an AI assistant");
    }
    // `AURORA_DEMO=1` in the assistant's configuration reaches a demo, never
    // the user's own viewer, and without it never a demo
    let demo = std::env::var_os("AURORA_DEMO").is_some();
    let folder = super::folder(demo).ok_or_else(|| anyhow::anyhow!("no data folder"))?;
    aurora_mcp_link::shim::run(&folder, account, &super::about_alone(), stdin().lock(), stdout());
    Ok(())
}
