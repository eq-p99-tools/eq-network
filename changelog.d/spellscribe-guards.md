- Retain Titanium's received world utility gate and active profile type
  separately from missing data. Encode the native `/spellscribe` utility only
  after both guards permit it through normal admission checks. This utility
  does not scribe a cursor item or imply server acceptance; other generations
  remain unsupported.
- Recognize the native profile-transition envelope only to invalidate the
  active admission's cached guard. Full replacement profile/spawn handling
  remains unsupported; cosmetic updates and other spawns do not invalidate it.
- **Breaking:** add `PlayerState::titanium_profile_type`,
  `WorldRules::spell_scribe_selector`, `SpellScribeSelector`,
  `SocialCommand::SpellScribe`, `Request::SpellScribe`,
  `Capability::SpellScribeUtility`, `Message::TitaniumProfileTransition` and
  `WorldEvent::ProfileTypeInvalidated`. Consumers must update explicit model
  initializers and exhaustive matches; the invalidation is admission scoped.
