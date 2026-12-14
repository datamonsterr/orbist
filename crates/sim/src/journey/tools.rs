use orbist_engine::execution::{TOOL_ADAPTERS, ToolCall, ToolError, revoke_tools, use_tool};

use super::{Action, Unsupported, execution::caller};
use crate::{Sim, world::FAILED};

impl Sim {
    fn granted_tool(&self, task: &str, tool: &str) -> bool {
        TOOL_ADAPTERS.contains(&tool)
            && self
                .world
                .bound
                .get(tool)
                .is_some_and(|owner| owner == task)
    }

    pub(super) fn tool(&mut self, device: &str, action: Action<'_>) -> Result<bool, Unsupported> {
        match action {
            Action::Invoke(task, tool)
                if self.granted_tool(task, tool)
                    && !(tool == "secret" && self.world.faults.contains_key(device)) =>
            {
                let peer = self.claimed(device)?;
                let writer = self.world.writer(device)?;
                let mut journal = self.world.journal(&writer)?;
                let call = ToolCall {
                    task,
                    tool,
                    peer: &peer,
                    now: self.now,
                };
                let mut service = caller(&mut self.world, device, &writer);
                match use_tool(&mut journal, &self.coordinator, &mut service, &call) {
                    Ok(_) => Ok(true),
                    Err(refused @ (ToolError::Revoked | ToolError::Ungranted)) => {
                        self.world.refuse(device, &refused.to_string())?;
                        Ok(true)
                    }
                    Err(_) => Err(FAILED),
                }
            }
            Action::Revoke(task) if self.world.bound.values().any(|owner| owner == task) => {
                let mut journal = self.world.journal(&self.world.home)?;
                revoke_tools(&mut journal, &mut self.coordinator, task).map_err(|_| FAILED)?;
                Ok(true)
            }
            _ => Ok(false),
        }
    }
}
