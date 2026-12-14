use orbist_protocol::Order;

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("execution is not wired yet")]
pub struct Closed;

pub fn dispatch(_order: &Order) -> Result<(), Closed> {
    Err(Closed)
}
