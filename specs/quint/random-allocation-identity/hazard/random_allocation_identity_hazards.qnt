// -*- mode: Bluespec; -*-
// One weakened rule per decision of the random-allocation-identity spec (../random_allocation_identity.qnt), each its own
// instance; the expected verdicts are in ../checks.toml. D1 has no hazard of its own: its never-reused promise holds
// only through D2's draw.
//   D2 (nonceReused):        the nonce survives a crash (c2 or c3), so the re-issue after a crash mints the same id again.
//   D3 (currentById):        the current allocation is picked by greatest id instead of greatest ordinal.
//   D4 (floorIgnoredByMint): the mint ignores the incarnation floor, so a redeclared id issues below it.
module raid_bugNonceReusedAcrossCrash {
  import random_allocation_identity(OFF = Set("nonceReused"), REC = false).* from "../random_allocation_identity"
}
module raid_bugCurrentByIdOrder {
  import random_allocation_identity(OFF = Set("currentById"), REC = false).* from "../random_allocation_identity"
}
module raid_bugFloorIgnoredByMint {
  import random_allocation_identity(OFF = Set("floorIgnoredByMint"), REC = false).* from "../random_allocation_identity"
}
