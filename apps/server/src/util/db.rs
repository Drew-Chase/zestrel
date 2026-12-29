use color_eyre::eyre::WrapErr;
use sqlx::{MySql, Pool, mysql::MySqlPoolOptions};
use tracing::*;

/// Connect to MySQL, or fail: an API that can't reach its data is no use.
pub async fn init_pool(url: &str) -> color_eyre::Result<Pool<MySql>> {
	let pool = MySqlPoolOptions::new()
		.max_connections(10)
		.connect(url)
		.await
		.wrap_err("can't reach the database, in development start it with `just db-up`")?;
	info!("Connected to database");

	// Going back to an older build must work on a database a newer one already upgraded.
	let mut migrations = sqlx::migrate!();
	migrations.set_ignore_missing(true).run(&pool).await?;
	Ok(pool)
}
