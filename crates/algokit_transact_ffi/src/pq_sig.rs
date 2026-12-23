use algokit_transact::Validate;
use ffi_macros::{ffi_func, ffi_record};
use serde::{Deserialize, Serialize};

use crate::{AlgoKitTransactError, SignedTransaction, Transaction, vec_to_array};

/// A native post-quantum signature authorizing a transaction (`pqsig`).
///
/// For Falcon-1024: `public_key` is the 1793-byte key, `scheme` is `"f1"`
/// (see [`pq_scheme_falcon1024`]), `signature` is the compressed signature
/// over `"TX" || encoded transaction` (e.g. from `algokit_crypto`'s
/// `falcon1024_raw_sign`), and `salt` is the account's address salt.
#[ffi_record]
pub struct PqSignature {
    /// The signer's PQ public key.
    pub public_key: Vec<u8>,
    /// Two-byte scheme identifier, e.g. `"f1"` for Falcon-1024.
    pub scheme: Vec<u8>,
    /// The signature over `"TX" || encoded transaction`.
    pub signature: Vec<u8>,
    /// Which PQ-compliant address of `public_key` this authorizes.
    pub salt: u8,
}

impl From<algokit_transact::PQSignature> for PqSignature {
    fn from(value: algokit_transact::PQSignature) -> Self {
        Self {
            public_key: value.public_key,
            scheme: value.scheme.to_vec(),
            signature: value.signature,
            salt: value.salt,
        }
    }
}

impl TryFrom<PqSignature> for algokit_transact::PQSignature {
    type Error = AlgoKitTransactError;

    fn try_from(value: PqSignature) -> Result<Self, Self::Error> {
        let pq_signature = Self {
            public_key: value.public_key,
            scheme: vec_to_array(&value.scheme, "PQ scheme")?,
            signature: value.signature,
            salt: value.salt,
        };
        // Reject signatures that algod would never accept: unsupported scheme,
        // missing or wrong-length public key, empty signature, or a salt
        // deriving an Ed25519-point address.
        pq_signature
            .validate()
            .map_err(|errors| AlgoKitTransactError::DecodingError {
                error_msg: format!("PQ signature validation failed: {}", errors.join("; ")),
            })?;
        Ok(pq_signature)
    }
}

/// The two-byte `pqsig` scheme identifier for Falcon-1024 (`"f1"`).
#[ffi_func]
pub fn pq_scheme_falcon1024() -> Vec<u8> {
    algokit_transact::PQ_SCHEME_FALCON1024.to_vec()
}

/// Returns a signed transaction carrying a native post-quantum signature
/// (`pqsig`) for the given scheme and public key.
///
/// `signature` must already cover `"TX" || encoded transaction` (for example
/// from `algokit_crypto_ffi::falcon1024_raw_sign`). The canonical PQ-compliant
/// salt for `scheme` and `public_key` is used.
#[ffi_func]
pub fn pq_sign_transaction(
    public_key: Vec<u8>,
    signature: Vec<u8>,
    scheme: Vec<u8>,
    txn: Transaction,
) -> Result<SignedTransaction, AlgoKitTransactError> {
    let scheme = vec_to_array(&scheme, "PQ scheme")?;
    let pq = algokit_transact::PQSignature::canonical(scheme, public_key, signature)?;
    pq.validate()
        .map_err(|errors| AlgoKitTransactError::DecodingError {
            error_msg: format!("PQ signature validation failed: {}", errors.join("; ")),
        })?;

    Ok(SignedTransaction {
        transaction: txn,
        signature: None,
        auth_address: None,
        multisignature: None,
        logic_signature: None,
        pq_signature: Some(pq.into()),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{SignedTransaction, decode_signed_transaction, encode_signed_transaction};
    use algokit_transact::test_utils::TransactionMother;

    /// A `PqSignature` whose salt is PQ-compliant for its (synthetic) public key,
    /// so it passes `TryFrom<PqSignature>` validation.
    fn valid_pq_signature() -> PqSignature {
        let public_key = vec![1u8; 1793];
        let (salt, _) = algokit_transact::canonical_pq_address(
            &algokit_transact::PQ_SCHEME_FALCON1024,
            &public_key,
        )
        .unwrap();
        PqSignature {
            public_key,
            scheme: pq_scheme_falcon1024(),
            signature: vec![2u8; 1200],
            salt,
        }
    }

    #[test]
    fn signed_transaction_with_pq_signature_round_trips_through_ffi() {
        let pq = valid_pq_signature();
        let stxn = SignedTransaction {
            transaction: TransactionMother::simple_payment().build().unwrap().into(),
            signature: None,
            auth_address: None,
            multisignature: None,
            logic_signature: None,
            pq_signature: Some(pq.clone()),
        };
        let encoded = encode_signed_transaction(stxn).unwrap();
        assert!(encoded.starts_with(b"\x82\xa5pqsig\x84\xa2pk"));
        let decoded = decode_signed_transaction(&encoded).unwrap();
        assert_eq!(decoded.pq_signature, Some(pq));
    }

    #[test]
    fn rejects_malformed_scheme() {
        let pq = PqSignature {
            public_key: vec![],
            scheme: b"f1x".to_vec(),
            signature: vec![],
            salt: 0,
        };
        assert!(algokit_transact::PQSignature::try_from(pq).is_err());
    }

    #[test]
    fn rejects_unsupported_scheme() {
        let pq = PqSignature {
            scheme: b"f2".to_vec(),
            ..valid_pq_signature()
        };
        let err = algokit_transact::PQSignature::try_from(pq)
            .expect_err("an unsupported 2-byte scheme must be rejected");
        assert!(
            err.to_string().contains("PQ signature validation failed")
                && err.to_string().contains("Unsupported PQ scheme"),
            "unexpected error: {err}"
        );
    }

    #[test]
    fn rejects_wrong_public_key_length() {
        let pq = PqSignature {
            public_key: vec![1u8; 1792],
            ..valid_pq_signature()
        };
        let err = algokit_transact::PQSignature::try_from(pq)
            .expect_err("a wrong-length Falcon-1024 public key must be rejected");
        assert!(
            err.to_string()
                .contains("Falcon-1024 public key must be 1793 bytes"),
            "unexpected error: {err}"
        );
    }

    #[test]
    fn rejects_empty_signature() {
        let pq = PqSignature {
            signature: vec![],
            ..valid_pq_signature()
        };
        let err = algokit_transact::PQSignature::try_from(pq)
            .expect_err("an empty PQ signature must be rejected");
        assert!(
            err.to_string()
                .contains("PQ signature bytes cannot be empty"),
            "unexpected error: {err}"
        );
    }

    #[test]
    fn pq_sign_transaction_attaches_canonical_pq_signature() {
        let expected = valid_pq_signature();
        let txn: Transaction = TransactionMother::simple_payment().build().unwrap().into();
        let signed = pq_sign_transaction(
            expected.public_key.clone(),
            expected.signature.clone(),
            expected.scheme.clone(),
            txn.clone(),
        )
        .unwrap();

        assert_eq!(signed.transaction, txn);
        assert!(signed.signature.is_none());
        assert_eq!(signed.pq_signature, Some(expected));

        let decoded =
            decode_signed_transaction(&encode_signed_transaction(signed).unwrap()).unwrap();
        assert_eq!(decoded.pq_signature, Some(valid_pq_signature()));
    }

    #[test]
    fn pq_sign_transaction_rejects_invalid_pq_signatures() {
        let pq = PqSignature {
            signature: vec![],
            ..valid_pq_signature()
        };
        let txn: Transaction = TransactionMother::simple_payment().build().unwrap().into();
        let err = pq_sign_transaction(pq.public_key, pq.signature, pq.scheme, txn)
            .expect_err("an empty PQ signature must be rejected");
        assert!(
            err.to_string()
                .contains("PQ signature bytes cannot be empty"),
            "unexpected error: {err}"
        );
    }
}
