// Copyright 2026 Brainwires. MIT OR Apache-2.0.

//! Crypto backend compatibility helpers shared across `crypto-aws-lc-rs` and
//! `crypto-ring` builds.

use crate::error::Error;
use crate::error::ErrorKind;

/// Fills `dest` with cryptographically secure random bytes from the active
/// `rtci` crypto provider.
pub(crate) fn fill_random(dest: &mut [u8]) {
  if let Ok(provider) = rtci::crypto::default_provider() {
    let _ = provider.random().fill(dest);
  }
}

/// Generates an RSA PKCS#8 v1 DER private key of `modulus_length` bits
/// (2048, 3072, or 4096).
///
/// Available when the `crypto-aws-lc-rs` feature is enabled. Under
/// `crypto-ring` alone, `ring` does not implement RSA key generation so this
/// returns [`ErrorKind::NotSupported`] (ECDSA P-256 generation and PEM import
/// of existing RSA certificates work under both backends).
#[cfg(feature = "crypto-aws-lc-rs")]
pub(crate) fn generate_rsa_pkcs8_der(
  modulus_length: u32,
) -> Result<Vec<u8>, Error> {
  let size = match modulus_length {
    2048 => aws_lc_rs::rsa::KeySize::Rsa2048,
    3072 => aws_lc_rs::rsa::KeySize::Rsa3072,
    4096 => aws_lc_rs::rsa::KeySize::Rsa4096,
    other => {
      return Err(Error::new(
        ErrorKind::NotSupported,
        format!(
          "An RSA modulus of {other} bits is not supported (2048, 3072 or 4096 are)"
        ),
      ));
    }
  };
  let pair = aws_lc_rs::rsa::KeyPair::generate(size)
    .map_err(|e| Error::new(ErrorKind::Operation, e.to_string()))?;
  let der = aws_lc_rs::encoding::AsDer::<
    aws_lc_rs::encoding::Pkcs8V1Der<'static>,
  >::as_der(&pair)
  .map_err(|e| Error::new(ErrorKind::Operation, e.to_string()))?;
  Ok(der.as_ref().to_vec())
}

#[cfg(not(feature = "crypto-aws-lc-rs"))]
pub(crate) fn generate_rsa_pkcs8_der(
  modulus_length: u32,
) -> Result<Vec<u8>, Error> {
  match modulus_length {
    2048 | 3072 | 4096 => Err(Error::new(
      ErrorKind::NotSupported,
      "RSASSA-PKCS1-v1_5 certificate generation requires the \
       `crypto-aws-lc-rs` feature (ECDSA P-256 is supported)"
        .to_string(),
    )),
    other => Err(Error::new(
      ErrorKind::NotSupported,
      format!(
        "An RSA modulus of {other} bits is not supported (2048, 3072 or 4096 are)"
      ),
    )),
  }
}
