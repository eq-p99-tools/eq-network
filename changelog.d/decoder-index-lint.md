- Deny `clippy::indexing_slicing` for `eq-network-game`'s code outside its
  tests, which ends F3 of the 2026-11-29 architecture review: a record is
  read through `read::`, a table through `get`, and each of the 67 encoders
  that write into a buffer they sized carries an `#[expect]` with the reason
  its positions hold. The answers to a confirmation and to a resurrection
  write into the offer with `get_mut`.
