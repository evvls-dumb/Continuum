use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
    time::Duration,
};

use rmcp::{
    ErrorData, RoleServer,
    model::{
        ClientNotification, ClientRequest, JsonRpcMessage, RequestId, ServerConfig, ServerResult,
    },
    service::{NotificationContext, RequestContext, RxJsonRpcMessage, Service, TxJsonRpcMessage},
    transport::Transport,
};
use tokio_util::sync::CancellationToken;

// Includes replies queued behind stdout. Leave room above the terminal-work limit
// so control calls can reach the service while terminal checks are long-polling.
const MAX_PENDING: usize = 64;

#[derive(Clone, Default)]
pub(super) struct Requests(Arc<Mutex<HashMap<RequestId, CancellationToken>>>);

impl Requests {
    fn admit(&self, id: RequestId) -> bool {
        let mut pending = self.0.lock().unwrap();
        if pending.len() >= MAX_PENDING || pending.contains_key(&id) {
            return false;
        }
        pending.insert(id, CancellationToken::new());
        true
    }

    fn token(&self, id: &RequestId) -> Option<CancellationToken> {
        self.0.lock().unwrap().get(id).cloned()
    }
}

struct Reply {
    requests: Requests,
    id: RequestId,
}

impl Drop for Reply {
    fn drop(&mut self) {
        self.requests.0.lock().unwrap().remove(&self.id);
    }
}

pub(super) struct BoundedTransport<T> {
    pub inner: T,
    pub requests: Requests,
    pub initialized: bool,
}

impl<T: Transport<RoleServer>> Transport<RoleServer> for BoundedTransport<T> {
    type Error = T::Error;

    fn send(
        &mut self,
        item: TxJsonRpcMessage<RoleServer>,
    ) -> impl Future<Output = Result<(), Self::Error>> + Send + 'static {
        let id = match &item {
            JsonRpcMessage::Response(response) => Some(&response.id),
            JsonRpcMessage::Error(error) => error.id.as_ref(),
            _ => None,
        };
        let reply = id.map(|id| Reply {
            requests: self.requests.clone(),
            id: id.clone(),
        });
        let cancelled = id
            .and_then(|id| self.requests.token(id))
            .is_some_and(|token| token.is_cancelled());
        let send = (!cancelled).then(|| self.inner.send(item));
        async move {
            let _reply = reply;
            match send {
                Some(send) => send.await,
                None => Ok(()),
            }
        }
    }

    async fn receive(&mut self) -> Option<RxJsonRpcMessage<RoleServer>> {
        loop {
            let item = self.inner.receive().await?;
            match &item {
                JsonRpcMessage::Request(request) => {
                    if self.requests.admit(request.id.clone()) {
                        return Some(item);
                    }
                    // No room to queue another response. Disconnect and let the
                    // service run its bounded drain and terminal cleanup.
                    tracing::warn!("MCP request backlog or duplicate pending request ID");
                    return None;
                }
                JsonRpcMessage::Notification(message) => match &message.notification {
                    ClientNotification::InitializedNotification(_) if !self.initialized => {
                        self.initialized = true;
                        return Some(item);
                    }
                    ClientNotification::CancelledNotification(cancelled) => {
                        if let Some(token) = cancelled
                            .params
                            .request_id
                            .as_ref()
                            .and_then(|id| self.requests.token(id))
                        {
                            token.cancel();
                        }
                    }
                    _ => {}
                },
                _ => {}
            }
            // Continuum has no server-initiated requests or subscriptions. Ignoring
            // their notifications here avoids creating an SDK task for each one.
            tokio::task::yield_now().await;
        }
    }

    async fn close(&mut self) -> Result<(), Self::Error> {
        tokio::time::timeout(Duration::from_secs(1), self.inner.close())
            .await
            .unwrap_or(Ok(()))
    }
}

pub(super) struct BoundedService<S> {
    pub inner: S,
    pub requests: Requests,
}

impl<S: Service<RoleServer>> Service<RoleServer> for BoundedService<S> {
    async fn handle_request(
        &self,
        request: ClientRequest,
        context: RequestContext<RoleServer>,
    ) -> Result<ServerResult, ErrorData> {
        let Some(token) = self.requests.token(&context.id) else {
            return self.inner.handle_request(request, context).await;
        };
        let shutdown = context.ct.clone();
        // Retain the request ID until RMCP hands us its reply, even on cancellation.
        // Otherwise an old canceled handler could end up replying to a newer call.
        tokio::select! {
            biased;
            _ = token.cancelled() => Ok(ServerResult::EmptyResult(().into())),
            _ = shutdown.cancelled() => Err(ErrorData::internal_error("MCP service is shutting down", None)),
            result = self.inner.handle_request(request, context) => result,
        }
    }

    async fn handle_notification(
        &self,
        notification: ClientNotification,
        context: NotificationContext<RoleServer>,
    ) -> Result<(), ErrorData> {
        self.inner.handle_notification(notification, context).await
    }

    fn get_info(&self) -> ServerConfig {
        self.inner.get_info()
    }

    fn supported_protocol_versions(
        &self,
    ) -> std::borrow::Cow<'static, [rmcp::model::ProtocolVersion]> {
        self.inner.supported_protocol_versions()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rmcp::transport::async_rw::AsyncRwTransport;
    use tokio::io::{AsyncBufReadExt, BufReader};

    #[test]
    fn pending_replies_hold_their_slot_until_released() {
        let requests = Requests::default();
        for id in 0..MAX_PENDING as i64 {
            assert!(requests.admit(RequestId::Number(id)));
        }
        assert!(!requests.admit(RequestId::Number(MAX_PENDING as i64)));
        let id = RequestId::Number(0);
        requests.token(&id).unwrap().cancel();
        assert!(!requests.admit(id.clone()));
        drop(Reply {
            requests: requests.clone(),
            id,
        });
        assert!(requests.admit(RequestId::Number(MAX_PENDING as i64)));
        assert!(!requests.admit(RequestId::Number(0)));
    }

    #[tokio::test]
    async fn a_reply_releases_its_slot_after_stdout_flushes() {
        let (writer, reader) = tokio::io::duplex(1);
        let requests = Requests::default();
        let id = RequestId::Number(1);
        assert!(requests.admit(id.clone()));
        let mut transport = BoundedTransport {
            inner: AsyncRwTransport::new(tokio::io::empty(), writer),
            requests: requests.clone(),
            initialized: true,
        };
        let send = transport.send(JsonRpcMessage::response(
            ServerResult::EmptyResult(().into()),
            id.clone(),
        ));
        tokio::pin!(send);
        tokio::select! {
            biased;
            _ = &mut send => panic!("reply exceeded the available pipe space"),
            _ = tokio::task::yield_now() => {}
        }
        assert!(requests.token(&id).is_some());
        let mut lines = BufReader::new(reader).lines();
        let (sent, line) = tokio::join!(send, lines.next_line());
        sent.unwrap();
        let response: serde_json::Value = serde_json::from_str(&line.unwrap().unwrap()).unwrap();
        assert_eq!(response["id"], 1);
        assert!(requests.token(&id).is_none());
    }
}
