# Titanium spell utility

`SocialCommand::SpellScribe` follows the native `/spellscribe` command. It is separate from `SpellbookCommand` and does not consume, move or scribe a cursor item.

The received world selector must be nonzero and the received active Titanium profile type must be zero. Both raw values are retained; absent information is unknown. A known disabled guard produces no request and no local success. Normal admission, freshness and lifecycle checks still apply.

The native profile-transition aggregate is recognized only far enough to invalidate this guard for the exact current spawn and admission. Its 389-byte envelope threshold does not establish a complete profile or successful replacement. The remainder, including replacement spawn and inventory state, is not implemented. Other-player, high-bit identity aliases, short envelopes and cosmetic appearance updates cannot invalidate this guard. A new decoded admission snapshot restores the received profile value.

The request contains the local player's name twice and a fixed utility selector. Command arguments and the selected target do not change the final request. No account privilege is inferred from either guard. Local encoding support does not establish a server handler: the checked EQEmu Titanium opcode table has no mapping for this utility. P99 acceptance has not been tested. There is no mapping for EQMac or RoF2.

`/gems` is a separate native game window, not the memorized-spell bar. This library does not implement that game or its UI.
