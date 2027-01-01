use qol_runtime::NotHere;

use crate::monitor::grant::{GrantError, I2cGrantState, RevokeOutcome};

const NO_I2C_GRANT: NotHere = NotHere::new(&[], "i2c uaccess grants require Linux");

pub(crate) fn grant() -> Result<(), GrantError> {
    Err(GrantError::unsupported(NO_I2C_GRANT))
}

pub(crate) fn revoke() -> Result<RevokeOutcome, GrantError> {
    Err(GrantError::unsupported(NO_I2C_GRANT))
}

pub(crate) fn state() -> I2cGrantState {
    I2cGrantState::Unsupported
}
