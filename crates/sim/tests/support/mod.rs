use orbist_protocol::Role;
use orbist_sim::{Sim, SimError};

pub async fn fleet(peers: &[(&str, Role)]) -> Result<Sim, SimError> {
    let mut sim = Sim::new("home", "team");
    for &(name, role) in peers {
        sim.add(name, role, "team")?;
        sim.pair(name).await?;
    }
    Ok(sim)
}
