#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Budget {
    pub limit: u64,
    pub spent: u64,
    pub reset: Option<u64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OverBudget {
    pub estimate: u64,
    pub spent: u64,
    pub limit: u64,
    pub reset: Option<u64>,
}

impl Budget {
    pub fn admit(self, estimate: u64) -> Result<(), OverBudget> {
        let fits = self.spent < self.limit && estimate <= self.limit - self.spent;
        if fits {
            Ok(())
        } else {
            Err(OverBudget {
                estimate,
                spent: self.spent,
                limit: self.limit,
                reset: self.reset,
            })
        }
    }
}
