use orbist_engine::execution::{Committed, EffectRecord};

fn forge(record: EffectRecord) -> Committed {
    Committed {
        id: String::new(),
        record,
    }
}

fn main() {}
