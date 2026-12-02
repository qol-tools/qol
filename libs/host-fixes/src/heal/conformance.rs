use super::{Heal, Tier, Trigger, REGISTERED_IDS};

fn is_clock(trigger: &Trigger) -> bool {
    match trigger {
        Trigger::Startup
        | Trigger::Event(_)
        | Trigger::Promoted
        | Trigger::Marked
        | Trigger::UserRequested => false,
    }
}

pub fn conformance(heal: &impl Heal) {
    let id = heal.id();
    assert!(!id.is_empty(), "a heal needs an id");
    assert!(
        REGISTERED_IDS.contains(&id),
        "heal id {id} is not in heal::REGISTERED_IDS"
    );
    let triggers = heal.triggers();
    assert!(!triggers.is_empty(), "heal {id} lists no trigger");
    assert!(
        !triggers.iter().any(is_clock),
        "heal {id} lists a clock trigger"
    );
    if heal.tier() != Tier::Reversible {
        return;
    }
    let Some(mutation) = heal.reversible() else {
        panic!("heal {id} is reversible and has no HostMutation");
    };
    assert!(
        !mutation.mutation_id().is_empty(),
        "heal {id} has a HostMutation with an empty id"
    );
}
