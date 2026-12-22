//! Serves HTTP to the website and to Twitch.

use std::{sync::Arc, time::Duration};

use axum::Router;
use hyper::server::conn::http1;
use hyper_util::{rt::TokioIo, service::TowerToHyperService};
use tokio::{
	net::TcpListener,
	sync::Semaphore,
	time::{sleep, timeout},
};

/// How many connections can be open at once. Others wait.
const CONNECTIONS: usize = 256;

/// Runs until it is dropped. Every connection is for one request, which has to
/// arrive and be answered in the given time.
pub async fn serve(listener: TcpListener, router: Router, limit: Duration) {
	let connections = Arc::new(Semaphore::new(CONNECTIONS));
	loop {
		let permit = Arc::clone(&connections).acquire_owned().await.expect("it is never closed");
		let stream = match listener.accept().await {
			Ok((stream, _)) => stream,
			Err(error) => {
				tracing::debug!(%error, "could not accept a connection");
				sleep(Duration::from_millis(100)).await;
				continue;
			}
		};
		let service = TowerToHyperService::new(router.clone());
		tokio::spawn(async move {
			let connection = http1::Builder::new().keep_alive(false).serve_connection(TokioIo::new(stream), service);
			// Someone who hangs up is not a problem.
			_ = timeout(limit, connection).await;
			drop(permit);
		});
	}
}
