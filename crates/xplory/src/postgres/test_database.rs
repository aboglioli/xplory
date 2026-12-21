use testcontainers::core::{IntoContainerPort, WaitFor};
use testcontainers::runners::AsyncRunner;
use testcontainers::{ContainerAsync, GenericImage, ImageExt};

use super::database::PostgresDatabase;

const IMAGE: &str = "docker.io/library/postgres";
const TAG: &str = "18.7-alpine";

pub struct TestDatabase {
    pub database: PostgresDatabase,
    pub url: String,
    _container: ContainerAsync<GenericImage>,
}

impl TestDatabase {
    pub async fn start() -> Self {
        let container = GenericImage::new(IMAGE, TAG)
            .with_exposed_port(5432.tcp())
            .with_wait_for(WaitFor::message_on_stderr(
                "database system is ready to accept connections",
            ))
            .with_env_var("POSTGRES_PASSWORD", "xplory")
            .with_env_var("POSTGRES_USER", "xplory")
            .with_env_var("POSTGRES_DB", "xplory")
            .start()
            .await
            .expect("the PostgreSQL test container starts");
        let port = container
            .get_host_port_ipv4(5432)
            .await
            .expect("the PostgreSQL test container publishes its port");
        let url = format!("postgres://xplory:xplory@127.0.0.1:{port}/xplory");
        let database = Self::connect_when_ready(&url).await;
        database.migrate().await.expect("the migrations apply");
        Self {
            database,
            url,
            _container: container,
        }
    }

    async fn connect_when_ready(url: &str) -> PostgresDatabase {
        for _ in 0..50 {
            if let Ok(database) = PostgresDatabase::connect(url, 5).await {
                return database;
            }
            tokio::time::sleep(std::time::Duration::from_millis(200)).await;
        }
        panic!("the PostgreSQL test container never accepted a connection");
    }
}
