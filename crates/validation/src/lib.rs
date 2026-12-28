//! Common validation logic shared by the Plimsoll contracts.
//!
//! Every contract maps [`ValidationError`] to its own appended error enum and
//! raises it through its local `check` helper. That keeps the validation rules
//! in one place while the numeric contract error codes stay stable.
#![no_std]

use soroban_sdk::{Bytes, String, Symbol};

pub const MAX_NAME_LEN: u32 = 64;
pub const MAX_URI_LEN: u32 = 256;
pub const MAX_WEBSITE_URI_LEN: u32 = 256;
pub const MAX_CONTACT_HASH_LEN: u32 = 64;

/// A validation rule failed. Contracts convert this into their own error.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ValidationError {
    /// A reporter name is empty or longer than [`MAX_NAME_LEN`].
    InvalidName,
    /// A document URI is empty or longer than [`MAX_URI_LEN`].
    InvalidUri,
    /// A document URI is shorter than the configured floor.
    UriTooShort,
    /// A reserve amount is negative.
    InvalidAmount,
    /// A stake change amount is zero or negative.
    InvalidStakeAmount,
    /// A timestamp is ahead of the current ledger.
    FutureTimestamp,
    /// Reporter metadata has an empty/overlong URI or an overlong hash.
    InvalidMetadata,
}

/// A non-empty name of at most [`MAX_NAME_LEN`] bytes.
pub fn validate_name(name: &String) -> Result<(), ValidationError> {
    if name.is_empty() || name.len() > MAX_NAME_LEN {
        return Err(ValidationError::InvalidName);
    }
    Ok(())
}

/// A document URI of 1..=[`MAX_URI_LEN`] bytes and at least `min_len` bytes.
pub fn validate_doc_uri(doc_uri: &String, min_len: u32) -> Result<(), ValidationError> {
    if doc_uri.is_empty() || doc_uri.len() > MAX_URI_LEN {
        return Err(ValidationError::InvalidUri);
    }
    if doc_uri.len() < min_len {
        return Err(ValidationError::UriTooShort);
    }
    Ok(())
}

/// A non-negative amount.
pub fn validate_non_negative_amount(amount: i128) -> Result<(), ValidationError> {
    if amount < 0 {
        return Err(ValidationError::InvalidAmount);
    }
    Ok(())
}

/// A strictly positive stake change amount.
pub fn validate_positive_amount(amount: i128) -> Result<(), ValidationError> {
    if amount <= 0 {
        return Err(ValidationError::InvalidStakeAmount);
    }
    Ok(())
}

/// A timestamp not in the future of `now`.
pub fn validate_timestamp(as_of: u64, now: u64) -> Result<(), ValidationError> {
    if as_of > now {
        return Err(ValidationError::FutureTimestamp);
    }
    Ok(())
}

/// Optional reporter metadata bounds.
pub fn validate_metadata(
    website_uri: &Option<String>,
    contact_hash: &Option<Bytes>,
) -> Result<(), ValidationError> {
    if let Some(uri) = website_uri {
        if uri.is_empty() || uri.len() > MAX_WEBSITE_URI_LEN {
            return Err(ValidationError::InvalidMetadata);
        }
    }
    if let Some(hash) = contact_hash {
        if hash.is_empty() || hash.len() > MAX_CONTACT_HASH_LEN {
            return Err(ValidationError::InvalidMetadata);
        }
    }
    Ok(())
}

/// A display name fits in a Soroban `Symbol` (enforced by the type itself).
pub fn display_name(_name: &Symbol) {}
