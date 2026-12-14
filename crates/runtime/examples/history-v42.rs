//! Produce a private, uncompressed snapshot for a schema-42 Supervisor.
use anyhow::{ensure, Result};
use pockymoe_runtime::Database;

fn main() -> Result<()> {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    ensure!(
        args.len() == 2,
        "usage: history-v42 SOURCE.sqlite NEW.sqlite"
    );
    Database::export_history_v42(args[0].as_ref(), args[1].as_ref())
}
