use testcontainers::bollard::errors::Error;
use testcontainers::core::client::ClientError;
use testcontainers::core::{IntoContainerPort, WaitFor};
use testcontainers::runners::AsyncRunner;
use testcontainers::{ContainerAsync, GenericImage, TestcontainersError};
use tokio::sync::Mutex;

static STARTING: Mutex<()> = Mutex::const_new(());

pub struct TestChromium {
    _container: ContainerAsync<GenericImage>,
    pub port: u16,
}

impl TestChromium {
    pub async fn start() -> Self {
        let _starting = STARTING.lock().await;
        let image = GenericImage::new("docker.io/chromedp/headless-shell", "162.0.8222.0")
            .with_exposed_port(9222.tcp())
            .with_wait_for(WaitFor::seconds(2));
        let mut retries = 2;
        let container = loop {
            match image.clone().start().await {
                Ok(container) => break container,
                Err(error) if retries > 0 && is_port_collision(&error) => retries -= 1,
                Err(error) => panic!("the Chromium test container could not start: {error}"),
            }
        };
        let port = container.get_host_port_ipv4(9222).await.unwrap();
        Self {
            _container: container,
            port,
        }
    }
}

fn is_port_collision(error: &TestcontainersError) -> bool {
    matches!(error, TestcontainersError::Client(ClientError::StartContainer(
        Error::DockerResponseServerError { message, .. }
    )) if message.contains("rootlessport listen tcp ") && message.contains("bind: address already in use"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_collision_publishing_the_port_can_start_another_container() {
        let failure = |message: &str| Error::DockerResponseServerError {
            status_code: 500,
            message: message.to_owned(),
        };
        let collision = "rootlessport listen tcp 0.0.0.0:42911: bind: address already in use";
        let start =
            |message| TestcontainersError::Client(ClientError::StartContainer(failure(message)));
        assert!(is_port_collision(&start(collision)));
        assert!(!is_port_collision(&start(
            "rootlessport listen tcp 0.0.0.0:80: bind: permission denied"
        )));
        assert!(!is_port_collision(&TestcontainersError::Client(
            ClientError::StopContainer(failure(collision))
        )));
    }
}
