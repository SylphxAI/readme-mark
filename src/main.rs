//! Mark binary entry — imperative shell only.

use mark::bootstrap::{self, Config};

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    if bootstrap::maybe_print_cli_and_exit() {
        return Ok(());
    }
    bootstrap::init_tracing();
    bootstrap::serve(Config::from_env()?).await
}
