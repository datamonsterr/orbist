use orbist_net::{Connection, NetError, Transport};
use orbist_protocol::{Envelope, Message, ProtocolError, Refusal, Timestamp, version_skew_detail};

use crate::{Coordinator, CoordinatorError, Device, coordinator::WireRefusal};

#[derive(Debug, thiserror::Error)]
pub enum SessionError {
    #[error(transparent)]
    Net(#[from] NetError),
    #[error(transparent)]
    Protocol(#[from] ProtocolError),
    #[error("refused: {}", detail.as_deref().map(str::to_owned).unwrap_or_else(|| reason.to_string()))]
    Refused {
        reason: Refusal,
        detail: Option<String>,
    },
    #[error("not leader, current coordinator is {leader}")]
    NotLeader { leader: String },
    #[error("device has no pinned home")]
    NotPaired,
    #[error("unexpected message {0:?}")]
    Unexpected(Box<Message>),
    #[error(transparent)]
    Ledger(#[from] crate::ReplicaError),
}

impl SessionError {
    pub(crate) fn allows_another_home(&self) -> bool {
        orbist_trace::skip!("Pure classification of retryable session errors");
        matches!(
            self,
            Self::Net(_)
                | Self::NotLeader { .. }
                | Self::Refused {
                    reason: Refusal::StaleGeneration,
                    ..
                }
        )
    }

    pub(crate) fn from_reply(message: Message) -> Self {
        orbist_trace::skip!("Pure conversion of a reply frame into a session error");
        match message {
            Message::NotLeader { leader } => Self::NotLeader { leader },
            Message::Refused { reason, detail } => Self::Refused { reason, detail },
            other => Self::Unexpected(Box::new(other)),
        }
    }
}

pub async fn serve<C: Connection>(
    coordinator: &mut Coordinator,
    connection: &mut C,
    now: Timestamp,
) -> Result<(), SessionError> {
    orbist_trace::event!("fleet.session_serve");
    let mut session = match coordinator.open(connection.peer().clone()) {
        Ok(session) => session,
        Err(CoordinatorError::Refused(reason)) => return refuse(connection, reason, None).await,
        Err(CoordinatorError::Failed(error)) => return Err(error.into()),
        Err(CoordinatorError::Store(_) | CoordinatorError::Durability(_)) => {
            return refuse(connection, Refusal::StorageUnavailable, None).await;
        }
    };
    send(connection, session.challenge()).await?;
    loop {
        let frame = connection.receive().await?;
        let reply = match Envelope::decode(&frame) {
            Ok(envelope) => coordinator.receive_detailed(&mut session, envelope.message, now),
            Err(ProtocolError::MajorOutOfWindow {
                offered,
                floor,
                ceiling,
            }) => Err(WireRefusal {
                reason: Refusal::MajorOutOfWindow,
                detail: Some(version_skew_detail(offered, floor, ceiling, None)),
            }),
            Err(error) => return Err(error.into()),
        };
        match reply {
            Ok(message) => send(connection, message).await?,
            Err(refusal) => return refuse(connection, refusal.reason, refusal.detail).await,
        }
    }
}

async fn refuse<C: Connection>(
    connection: &mut C,
    reason: Refusal,
    detail: Option<String>,
) -> Result<(), SessionError> {
    orbist_trace::event!("fleet.session_refused", "reason": reason);
    send(
        connection,
        Message::Refused {
            reason,
            detail: detail.clone(),
        },
    )
    .await?;
    Err(SessionError::Refused { reason, detail })
}

pub(crate) async fn send<C: Connection>(
    connection: &mut C,
    message: Message,
) -> Result<(), SessionError> {
    Ok(connection.send(Envelope::new(message).encode()?).await?)
}

pub async fn exchange<H: Transport, D: Transport>(
    coordinator: &mut Coordinator,
    home: &H,
    device: &mut Device,
    transport: &D,
    now: Timestamp,
) -> Result<(), SessionError> {
    let server = async {
        while let Ok(mut connection) = home.accept().await {
            let _ended = serve(coordinator, &mut connection, now).await;
        }
        std::future::pending().await
    };
    tokio::select! {
        biased;
        result = device.sync(transport) => result,
        result = server => result,
    }
}
