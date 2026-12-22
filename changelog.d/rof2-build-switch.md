- Put the unfinished RoF2 client behind the Cargo feature `rof2`, off by
  default. The `GameDialect::Rof2` and `ServerProtocol::EqEmuRof2` variants
  stay in every build. Without the feature, a configuration for RoF2 is
  refused with an error that names it.
- Move `rof2_pools::Pool` to `world::Pool`.
