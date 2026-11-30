// -*- mode: Bluespec; -*-
// Teeth for the operator tunnel session (../tunnel_session.qnt): each instance is the approved rules with the rule of ONE
// decision switched off (OFF). Expected verdicts are in ../checks.toml.

// DD-3 (ADR-0374): END(Completed) is declared when the guest's EOF was read (one direction) and END skips the flush
module tunnel_bugEagerEnd { import tunnel_session(OFF = Set("eagerEnd"), REC = false).* from "../tunnel_session" }
// DD-4 (ADR-0375): one task relays both directions and awaits the guest write inline
module tunnel_bugSerialRelay { import tunnel_session(OFF = Set("serial"), REC = false).* from "../tunnel_session" }
// DD-6 (ADR-0377): the owner dials the row's address instead of the allocation's own lease
module tunnel_bugDialByAddr { import tunnel_session(OFF = Set("byAddr"), REC = false).* from "../tunnel_session" }
// DD-8 (ADR-0379): shutdown closes admission and waits, but cancels no session: it never drains (checked: DrainProgress)
module tunnel_bugNoCancel { import tunnel_session(OFF = Set("noCancel"), REC = false).* from "../tunnel_session" }
// DD-10 (ADR-0374, ADR-0377): the END cause is taken from the first guest event, not from the owner's lease fact, and the
// conductor does not wake on the lease fact with no guest event (checked: EndOnceAndTruthful)
module tunnel_bugFirstEventCause { import tunnel_session(OFF = Set("firstEvent"), REC = false).* from "../tunnel_session" }
