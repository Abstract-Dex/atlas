//! The `atlas` command: one binary, three process roles.

use std::path::PathBuf;

use anyhow::Result;
use atlas::{app::App, config::Config};
use clap::{Parser, Subcommand};

#[derive(Parser)]
#[command(version, about)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Serve the API and the console.
    Serve,
    /// Process ingestion jobs.
    Worker,
    /// Generate the install's secrets if they are missing.
    Init {
        #[arg(long, env = "ATLAS_SECRETS_DIR", default_value = "/secrets")]
        dir: PathBuf,
    },
    /// Give the user a new random password, print it, and sign out every session.
    ResetPassword,
}

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()))
        .init();
    match Cli::parse().command {
        Command::Init { dir } => atlas::init::run(&dir),
        Command::ResetPassword => {
            let db = sqlx::PgPool::connect(&Config::from_env()?.database_url).await?;
            match atlas::users::reset_password(&db).await? {
                Some((user, password)) => println!("New password for {}: {password}\nEvery session was signed out.", user.name),
                None => println!("There is no user yet: open the console to create one."),
            }
            Ok(())
        }
        Command::Serve => {
            let config = Config::from_env()?;
            let bind = config.bind;
            let app = App::start(config).await?;
            if let Err(error) = atlas::catalog::refresh(&app).await {
                tracing::warn!(error = format!("{error:#}"), "could not fetch the catalog; use Refresh models later");
            }
            let listener = tokio::net::TcpListener::bind(bind).await?;
            tracing::info!(%bind, "atlas serve listening");
            axum::serve(listener, atlas::web::router(app)).await?;
            Ok(())
        }
        Command::Worker => {
            let app = App::start(Config::from_env()?).await?;
            let converter = std::sync::Arc::new(atlas::converter::Converter::new(&app.config.models_dir)?);
            let loops = std::thread::available_parallelism().map_or(1, |n| n.get());
            atlas::worker::spawn(app, converter, loops);
            tracing::info!(loops, "atlas worker claiming jobs");
            std::future::pending().await
        }
    }
}
