use orbist_net::{Connection, NetError, Transport};
use orbist_protocol::{Envelope, Message, ProtocolError, Refusal, Timestamp};

use crate::{Coordinator, CoordinatorError, Device};

#[derive(Debug, thiserror::Error)]
pub enum SessionError {
    #[error(transparent)]
    Net(#[from] NetError),
    #[error(transparent)]
    Protocol(#[from] ProtocolError),
    #[error("refused: {0}")]
    Refused(Refusal),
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
        matches!(
            self,
            Self::Net(_) | Self::NotLeader { .. } | Self::Refused(Refusal::StaleGeneration)
        )
    }

    pub(crate) fn from_reply(message: Message) -> Self {
        match message {
            Message::NotLeader { leader } => Self::NotLeader { leader },
            Message::Refused { reason } => Self::Refused(reason),
            other => Self::Unexpected(Box::new(other)),
        }
    }
}

pub async fn serve<C: Connection>(
    coordinator: &mut Coordinator,
    connection: &mut C,
    now: Timestamp,
) -> Result<(), SessionError> {
    let mut session = match coordinator.open(connection.peer().clone()) {
        Ok(session) => session,
        Err(CoordinatorError::Refused(reason)) => return refuse(connection, reason).await,
        Err(CoordinatorError::Failed(error)) => return Err(error.into()),
        Err(CoordinatorError::Store(_) | CoordinatorError::Durability(_)) => {
            return refuse(connection, Refusal::StorageUnavailable).await;
        }
    };
    send(connection, session.challenge()).await?;
    loop {
        let frame = connection.receive().await?;
        let reply = match Envelope::decode(&frame) {
            Ok(envelope) => coordinator.receive(&mut session, envelope.message, now),
            Err(ProtocolError::MajorOutOfWindow { .. }) => Err(Refusal::MajorOutOfWindow),
            Err(error) => return Err(error.into()),
        };
        match reply {
            Ok(message) => send(connection, message).await?,
            Err(reason) => return refuse(connection, reason).await,
        }
    }
}

async fn refuse<C: Connection>(connection: &mut C, reason: Refusal) -> Result<(), SessionError> {
    send(connection, Message::Refused { reason }).await?;
    Err(SessionError::Refused(reason))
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
