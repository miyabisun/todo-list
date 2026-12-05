mod logging;
mod port;

use std::{error::Error, net::SocketAddr};

use todo_list::{notify, store::Store};
use tokio::net::TcpListener;
use tracing::info;

#[tokio::main]
async fn main() -> Result<(), Box<dyn Error>> {
    logging::init();

    let data_dir = std::env::var_os("APP_DATA_DIR").unwrap_or_else(|| "data/todos".into());
    let store = Store::open(data_dir)?;
    let notifier = notify::Notifier::new(notify::webhook_url_from_env()?);
    let bind_addr = SocketAddr::from(([0, 0, 0, 0], port::from_env()?));
    let listener = TcpListener::bind(bind_addr).await?;
    info!(
        %bind_addr,
        data_dir = %store.dir().display(),
        discord_notify = notifier.is_configured(),
        "server listening"
    );

    axum::serve(listener, todo_list::app_with_notifier(store, notifier))
        .with_graceful_shutdown(shutdown_signal())
        .await?;

    info!("server stopped");
    Ok(())
}

async fn shutdown_signal() {
    let ctrl_c = async {
        tokio::signal::ctrl_c()
            .await
            .expect("failed to install Ctrl-C handler");
    };

    #[cfg(unix)]
    let terminate = async {
        tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
            .expect("failed to install SIGTERM handler")
            .recv()
            .await;
    };

    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    tokio::select! {
        () = ctrl_c => {},
        () = terminate => {},
    }

    info!("shutdown signal received");
}
