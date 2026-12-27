- Let hosts read melee reach in EQ units with `abilities::melee_reach` and
  deserialize `abilities::Ability` and `combat::ConColor` through Serde.
- Check inclusive difficulty limits with `combat::ConColor::at_most`. An
  unknown color on either side always fails the check.
