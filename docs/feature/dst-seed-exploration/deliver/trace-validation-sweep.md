# Trace validation sweep record

- Commit: `73c774c09ea8cf0b82b638b6d6bbbb94c17d46a7` (the only local change was the Serena tool config, which the run does not read)
- Command: `cargo xtask metal run -- cargo run -p overdrive-sim --bin dst -- --seeds 16 --validate-every 1`
- Metal run: `b8b87b8678356749d7faf868`, substrate native, quint 0.32.0
- Date: 2026-12-27
- Result: exit 0; 304 scenario runs passed, none failed; quint validated 40 traces and rejected none. The 40 not validated are volume traces whose schedule holds a row the spec has no action for (an attack or create-failure row), each reported with that reason.

Retained so the review finding that no real validation run was on record (D1) has the executed output, not a narrated one.

## Output

```
     Running `target/debug/dst --seeds 16 --validate-every 1`
sweep root seed: 15894198600332770039
invariant: sim-observation-lww-converges seed=4226787563330345338 status=pass tick=1 host=cluster digest=ecd1a868abc0fc24ecc1bd727a19221385d94be0e23c3a3c140b3613753fe7b4
invariant: replay-equivalence-provision-record seed=4226787563330345338 status=pass tick=18 host=host-0 digest=9f922eff1b4038cca23cc88254b81da674c6e5e978aaf15a1d006a03eb93800c
invariant: write-through-ordering seed=4226787563330345338 status=pass tick=1 host=host-0 digest=84eacce7d6bf360aaf9c3ddb12981b182a41417522f69f46454b97d89fa19910
invariant: hydrator-eventually-converges seed=4226787563330345338 status=pass tick=2 host=host-0 digest=a0c517cfdea613a046353c8644e9382bb3c21bb9bcc20f38ae5937539fcabc0d
invariant: exit-event-observable-outcome seed=4226787563330345338 status=pass tick=1 host=host-0 digest=3359dc75701e4f9012e7ad4e1356fd1351ccda0f430c290c67fae1838c0e5a13
invariant: terminal-contention-converges seed=4226787563330345338 status=pass tick=1 host=host-0 digest=9a92ac1c30c0682e1a4688f977de95ac8c0375eb754487a704ae3031790245c3
invariant: workload-gc-orphan-converges seed=4226787563330345338 status=pass tick=1 host=host-0 digest=f59a51a3b2392ef39bb6d8fd20bd7a67f3e63ebe3f97c728f8ec023520073b5e
invariant: workload-gc-resubmit-creates-fresh seed=4226787563330345338 status=pass tick=1 host=host-0 digest=f38a2450c66613b552ce3ac6bd515c7155cdbc70e3544f2dcfff56a34883a114
invariant: workflow-journal-write-ordering seed=4226787563330345338 status=pass tick=1 host=host-0 digest=f45e1defe92d1e0590e01ed169dda82665212229450c6e422397b87d5e50b974
invariant: workflow-exactly-once-effect-on-resume seed=4226787563330345338 status=pass tick=6 host=host-0 digest=3ac43749ac24ede83b5e9accfbbbb2b471690ac408db3201ded190b738bc54f9
invariant: workflow-budget-exhaustion-mints-terminal seed=4226787563330345338 status=pass tick=7 host=host-0 digest=40d448761f6a1dc547078c4a16720b831639ae7e6d27379a7bf6978415fe011f
invariant: workflow-per-step-retry-policy-governs-redrive seed=4226787563330345338 status=pass tick=5 host=host-0 digest=9598013f205bb355525358e59083174c6f68ed961575128562b6b7beca48af65
invariant: svid-running-set-holds-valid-svid seed=4226787563330345338 status=pass tick=1 host=host-0 digest=394ce2893267a694c987f754b1d6148c98d9ed78bdc99e32d747c10170f95aed
invariant: vm-reclamation-converges seed=4226787563330345338 status=pass tick=2 host=host-0 digest=ea98b901af6132b8e63216b4e95516197da0a98ef670ac6866999320fb9e2d9d
invariant: gateway-application-generation-lifecycle-is-safe seed=4226787563330345338 status=pass tick=1 host=gateway-node digest=1b71d1ac445e211ead7fa40699d932092b5d0ce0a965c1ff45917da9d483e30b
invariant: gateway-application-shutdown-converges seed=4226787563330345338 status=pass tick=1 host=gateway-node digest=c10602717545220c6571a5c4a5ab25e8a4c3ad1a68ff9554af9791a88dac2fa5
invariant: volume-single-writer seed=4226787563330345338 status=pass tick=1 host=host-0 digest=c385341e02925f9a65bfbdeff18ae0bf607f442d03e14622462d4c587cca3e2e
invariant: volume-data-survives-restart seed=4226787563330345338 status=pass tick=1 host=host-0 digest=550013f3d22b080a6a72ad158759d27ff1e6c5df571fde74cdefa281fbdfa8f9
invariant: volume-no-drain-failure-charges-budget seed=4226787563330345338 status=pass tick=1 host=host-0 digest=972113adc6d7be3ddfc79fbdb9c4db0e3333e1aa3862df6a4562f60f3531b3b7
invariant: sim-observation-lww-converges seed=2404306602321833021 status=pass tick=1 host=cluster digest=bc9286eebd1f93f0fba6bf2c1b33471dd5fa132bbac264077fbd48f506bc116c
invariant: replay-equivalence-provision-record seed=2404306602321833021 status=pass tick=19 host=host-0 digest=c1c90b97d54e1d9fa67ccc961154b8f13ec497ef3ad619cbf7971e7ef57e2a0d
invariant: write-through-ordering seed=2404306602321833021 status=pass tick=1 host=host-0 digest=da63cbd2fcfed3b0daa1dcaac16ef0db43a19ac2883fc397b42cd60f849c7130
invariant: hydrator-eventually-converges seed=2404306602321833021 status=pass tick=1 host=host-0 digest=02628fa58dda8f508f695f05ad87ab302f6ab87840b865f01371ce2cdf27309f
invariant: exit-event-observable-outcome seed=2404306602321833021 status=pass tick=1 host=host-0 digest=a9da49db54d01e2163b5af6c4c09c2099b9ddb60e892f754ab62abba64f880a7
invariant: terminal-contention-converges seed=2404306602321833021 status=pass tick=1 host=host-0 digest=ca1f47a44261501a11a95bf25be0f2d2d8977f904dac0e91d57213079261a9a8
invariant: workload-gc-orphan-converges seed=2404306602321833021 status=pass tick=1 host=host-0 digest=5597cba7a8028046e7f00c1403a0cb6609d00cba7ad7d591805701b2bf8b070b
invariant: workload-gc-resubmit-creates-fresh seed=2404306602321833021 status=pass tick=1 host=host-0 digest=f560739a43264b2c33cefa97cf494883317bdac11cb7587d516b4645a3adf047
invariant: workflow-journal-write-ordering seed=2404306602321833021 status=pass tick=4 host=host-0 digest=f66c3c16a25208c1e49a57aae2b64ea2ad63d15452dc354857b776701da0631a
invariant: workflow-exactly-once-effect-on-resume seed=2404306602321833021 status=pass tick=11 host=host-0 digest=c856c3df614a480018eb3f7c406d792082dc76e53df77bce3c22927334caf2b7
invariant: workflow-budget-exhaustion-mints-terminal seed=2404306602321833021 status=pass tick=6 host=host-0 digest=c9b6601d894c4bbbf31e0906955fee868ff949cb49b6f1962ae7839e19d8fb81
invariant: workflow-per-step-retry-policy-governs-redrive seed=2404306602321833021 status=pass tick=5 host=host-0 digest=105e49bf14b57f09bfff8bfeea2ade59fee99f5f6b4f60803bd62f006e651d7a
invariant: svid-running-set-holds-valid-svid seed=2404306602321833021 status=pass tick=1 host=host-0 digest=aeb4c443f243313af7ce415e2cbc73349b95bc934f234a572d679142883c9d22
invariant: vm-reclamation-converges seed=2404306602321833021 status=pass tick=1 host=host-0 digest=a3bc1da9f282cc8fbc9295a24902fc9a7b18afeaf4399f48d0a2bc49f284a722
invariant: gateway-application-generation-lifecycle-is-safe seed=2404306602321833021 status=pass tick=1 host=gateway-node digest=0b678e6f245d0433445be57d2a8ad406d1aca1a307894cd24ee91f68d3793f93
invariant: gateway-application-shutdown-converges seed=2404306602321833021 status=pass tick=1 host=gateway-node digest=1ba2ea8a12071262b9ce299bdbca12bf0d86a5c987b071312689fb55480e0c44
invariant: volume-single-writer seed=2404306602321833021 status=pass tick=1 host=host-0 digest=ed32464ed55ee2a7fb1da86c9aac26256e11dd33e1bbb9a610b0dcf5f94d9bd6
invariant: volume-data-survives-restart seed=2404306602321833021 status=pass tick=1 host=host-0 digest=ff5e39393ad399d8f0517f111b851ef3d9e8766399dc8574e7a30540f4e181b2
invariant: volume-no-drain-failure-charges-budget seed=2404306602321833021 status=pass tick=2 host=host-0 digest=df1c7a37421a33f61c8be6bddd8f476372e84992cbc0128e7582492e57d43fd8
invariant: sim-observation-lww-converges seed=9390952590604219306 status=pass tick=1 host=cluster digest=1c527591d36a699171125d5c4dc33459ac73b1882b4c528e287257538ee407f3
invariant: replay-equivalence-provision-record seed=9390952590604219306 status=pass tick=26 host=host-0 digest=fea5ab3f8e053fb1b98a5aa45f4e1042de051f1b1ccb8ed5fe70f0fbce6bccdc
invariant: write-through-ordering seed=9390952590604219306 status=pass tick=1 host=host-0 digest=535345a6ccd1710307292d924c8b98001f4fdb218f514dc8e0ccbbd4acb6d2c4
invariant: hydrator-eventually-converges seed=9390952590604219306 status=pass tick=1 host=host-0 digest=2aa3ce012994456f8d8492c180f661b0c174f36d4e5ebad4b69467e69c30b985
invariant: exit-event-observable-outcome seed=9390952590604219306 status=pass tick=1 host=host-0 digest=182ad32d5b1aa9ef43643723978053d98242028aaabc731160bcf0c3c4fd2caa
invariant: terminal-contention-converges seed=9390952590604219306 status=pass tick=1 host=host-0 digest=d57751e4105b9d589c7f24adb38a36af9bc7f673b99a91867d3eff35fa572a39
invariant: workload-gc-orphan-converges seed=9390952590604219306 status=pass tick=1 host=host-0 digest=40d524c4b853560cd20577b69cd3e0d467a60837fd4dede67f9ca6fdd5289228
invariant: workload-gc-resubmit-creates-fresh seed=9390952590604219306 status=pass tick=1 host=host-0 digest=b3be701158dc2dc0822b9cd3b185ddede3c8356c00d5a87d4569e55d239427ac
invariant: workflow-journal-write-ordering seed=9390952590604219306 status=pass tick=1 host=host-0 digest=3aaff62d7ac69f2f91754ca2932d5d00e05190ecd72bb85582acd22ec0138361
invariant: workflow-exactly-once-effect-on-resume seed=9390952590604219306 status=pass tick=6 host=host-0 digest=143e1f4333ee16e9f0e81cdf7a7f97f7b9531baec2875d0fbd761bd6affada82
invariant: workflow-budget-exhaustion-mints-terminal seed=9390952590604219306 status=pass tick=7 host=host-0 digest=5db09d0ebbc97e1b84c85548f72009a427b9fb22a46a12eb91579cd30a86e058
invariant: workflow-per-step-retry-policy-governs-redrive seed=9390952590604219306 status=pass tick=7 host=host-0 digest=54b06d9fe48dfe99a852c78e8baa71189408b713c65ad98a4c6601a35e8318da
invariant: svid-running-set-holds-valid-svid seed=9390952590604219306 status=pass tick=1 host=host-0 digest=263c2c1f117bb21b1a4995151a6fa04e1c9a8a1c0f9e6786e0baacfdc7ed2866
invariant: vm-reclamation-converges seed=9390952590604219306 status=pass tick=2 host=host-0 digest=201dab97fa1f41bac1b56b369f93c35eea55f645d25039ddf08280a27257add5
invariant: gateway-application-generation-lifecycle-is-safe seed=9390952590604219306 status=pass tick=1 host=gateway-node digest=db81b904ae996e582ef3a4755fa6e780fa17263aaa84573e2b558fdda58d6ebd
invariant: gateway-application-shutdown-converges seed=9390952590604219306 status=pass tick=1 host=gateway-node digest=43241bda43faf00f3aee7049ffc50ebaf6924ca039991ae56d9d5e6bfbeccdc7
invariant: volume-single-writer seed=9390952590604219306 status=pass tick=1 host=host-0 digest=5c987501928131ae94959f6aca3888bc349de2cdbbec62190ff4d5e812a1ef59
invariant: volume-data-survives-restart seed=9390952590604219306 status=pass tick=1 host=host-0 digest=858e83e8112b6569b7c38bb17f64db94fa8700adb1bf4986720037b6396b6fc6
invariant: volume-no-drain-failure-charges-budget seed=9390952590604219306 status=pass tick=1 host=host-0 digest=ac4e722fccfb1ace996e00871549c05badab6e789c82d0ea261f8eff0a68c668
invariant: sim-observation-lww-converges seed=8207805708983203325 status=pass tick=1 host=cluster digest=2aaf7ba27a571cd2d0b726c2aae2bca2c6afc38df716538e74dfdf408a55dc1f
invariant: replay-equivalence-provision-record seed=8207805708983203325 status=pass tick=30 host=host-0 digest=171dbf7a435c653faa633e491a4f59022d5e3bc575898b6c0bec7ac8d3e5dfe0
invariant: write-through-ordering seed=8207805708983203325 status=pass tick=1 host=host-0 digest=ea4f8af9c271ab172d468e96d60ab1d9f374b7391fae7e803faecdcd4f7c005f
invariant: hydrator-eventually-converges seed=8207805708983203325 status=pass tick=1 host=host-0 digest=ffd5732bc95dd70c0bc14e19e82331e5f5b7a21dd5e4cb677bce69ef10fc81ce
invariant: exit-event-observable-outcome seed=8207805708983203325 status=pass tick=1 host=host-0 digest=1c2664472fabab6635d28525a43d574feac88fa3367ab52f0557567e3a1d531c
invariant: terminal-contention-converges seed=8207805708983203325 status=pass tick=1 host=host-0 digest=b97460209140d8e19916ca02d6e5621b5828e44565eb199a0b89624916d3d088
invariant: workload-gc-orphan-converges seed=8207805708983203325 status=pass tick=1 host=host-0 digest=e145dee9f1f24c1205767d0fa460a3e26a5402ebe58fb84b18ce6b97604f48c3
invariant: workload-gc-resubmit-creates-fresh seed=8207805708983203325 status=pass tick=1 host=host-0 digest=499d61236e23720a07a7771a953b916970b22e413f0c497b83ae7b75913039e1
invariant: workflow-journal-write-ordering seed=8207805708983203325 status=pass tick=19 host=host-0 digest=70ea7eb4ae86ab1373344c912939d7c883d9883c6fc6e2c458d7a3050982a37d
invariant: workflow-exactly-once-effect-on-resume seed=8207805708983203325 status=pass tick=13 host=host-0 digest=8f53369b54998daa9f5bb4ebf125b73318e0a7009f9bb50ce888b85595714a66
invariant: workflow-budget-exhaustion-mints-terminal seed=8207805708983203325 status=pass tick=5 host=host-0 digest=8726c245d71fd97399c2c279ccd23351d503b089ce44396e946ddf1fadc80c0f
invariant: workflow-per-step-retry-policy-governs-redrive seed=8207805708983203325 status=pass tick=5 host=host-0 digest=62120d8f8cbd86213b9f73c9e28fcd6296f11bd216c1228541d86e4cf0e5dc6e
invariant: svid-running-set-holds-valid-svid seed=8207805708983203325 status=pass tick=1 host=host-0 digest=63f16862ca87be117609555b26447e513b91ccc0530c754ffdfbc4f71e522897
invariant: vm-reclamation-converges seed=8207805708983203325 status=pass tick=1 host=host-0 digest=57e29049d92b2c737d9441cc1ec0ab181137445d6fed5ee446915c48e932fad0
invariant: gateway-application-generation-lifecycle-is-safe seed=8207805708983203325 status=pass tick=1 host=gateway-node digest=289a1eb777c7553bfa7c21b10ba936a0a22f6213fa45a7416f6f3206f1ab26a5
invariant: gateway-application-shutdown-converges seed=8207805708983203325 status=pass tick=1 host=gateway-node digest=0e90489fcbab41564368961a8cd00292c9b8053aba9ab17bb8485861caa711f7
invariant: volume-single-writer seed=8207805708983203325 status=pass tick=1 host=host-0 digest=e5e39100b1e2e0940bf470f574875b26ff094aa605c22d9344e4319c667d19b2
invariant: volume-data-survives-restart seed=8207805708983203325 status=pass tick=1 host=host-0 digest=8d34d6cc95007bc0f459dcc59161a77e2a166d9b1d0a21f64f0c62a83b5430cf
invariant: volume-no-drain-failure-charges-budget seed=8207805708983203325 status=pass tick=2 host=host-0 digest=d2de3b8d79ab243287fa0a5181c81b4498a5554e23af3772760deb760f6cefe5
invariant: sim-observation-lww-converges seed=2296761390421922755 status=pass tick=1 host=cluster digest=3c06cf1ec7b97716f639739b90174226b3a6121e9af3ecec875e67f36eefae53
invariant: replay-equivalence-provision-record seed=2296761390421922755 status=pass tick=71 host=host-0 digest=25fc75ef86df2e4e000479cfa4ca6666bd69000deaa08e733d1bb5422b607409
invariant: write-through-ordering seed=2296761390421922755 status=pass tick=1 host=host-0 digest=5d9333d4abb1910c8d948e10a9513f9bfbba29856859e3e0ee22d1ecb55190de
invariant: hydrator-eventually-converges seed=2296761390421922755 status=pass tick=2 host=host-0 digest=26a83dfc0295a0b697dd9c45dfcbc38ad2cce38d51daeb5d7b6526a5de586046
invariant: exit-event-observable-outcome seed=2296761390421922755 status=pass tick=1 host=host-0 digest=783ae881fd4d8f78b0c5e56e7f131ee27bd7f43c52acc9ee645ab43a619fce6c
invariant: terminal-contention-converges seed=2296761390421922755 status=pass tick=2 host=host-0 digest=b07d7e6512d52b0fce8ca4f1c1872ad65a777c73b5afa34adaaa347bb59aa2b2
invariant: workload-gc-orphan-converges seed=2296761390421922755 status=pass tick=1 host=host-0 digest=5af98514ec37e42fa580c639d8247067ab6405ffebec35a639f0bd298ffe3d03
invariant: workload-gc-resubmit-creates-fresh seed=2296761390421922755 status=pass tick=1 host=host-0 digest=43c8e0c94fb8a27778a806dd0065fbae15eeb83e0e7fe9db0493cd651bf83fd6
invariant: workflow-journal-write-ordering seed=2296761390421922755 status=pass tick=11 host=host-0 digest=99d7dbda239e55c9b0f1f179605ee7b67857c59604c71df2bf32a38deed51d40
invariant: workflow-exactly-once-effect-on-resume seed=2296761390421922755 status=pass tick=1 host=host-0 digest=d9dada25bb9f649f4e41d750ae260a0b324bbe72bfb4e25f0a2d93da251623ce
invariant: workflow-budget-exhaustion-mints-terminal seed=2296761390421922755 status=pass tick=6 host=host-0 digest=1cdb0531df99638bc88e82ebbe84ca29387c63b4a9759cefb66cea91257852ef
invariant: workflow-per-step-retry-policy-governs-redrive seed=2296761390421922755 status=pass tick=3 host=host-0 digest=03d744334eee25a342ea345adb3393457539d08922774c2335386cb733a8cece
invariant: svid-running-set-holds-valid-svid seed=2296761390421922755 status=pass tick=1 host=host-0 digest=205a4d59fa1d31558faea561c7770c670f5f3539b84ea06d1e0370f675ee3d1b
invariant: vm-reclamation-converges seed=2296761390421922755 status=pass tick=1 host=host-0 digest=24e520d6b7bf9e7f6c008971bcad9c9a14b0e5f6142b603f3928a7f8428d5197
invariant: gateway-application-generation-lifecycle-is-safe seed=2296761390421922755 status=pass tick=1 host=gateway-node digest=e21cf94813efde6e1316019d9e663a5b85948c255165161a095866eccf4b66ec
invariant: gateway-application-shutdown-converges seed=2296761390421922755 status=pass tick=1 host=gateway-node digest=8981b52cd17a47e6e95cf7ae077c9bb8aa393381afa4740f66eb90a32eb1bd25
invariant: volume-single-writer seed=2296761390421922755 status=pass tick=1 host=host-0 digest=86f10312a389f25586cb62c89edf3206989ceeea70a9e87cec0ca63ed544cd18
invariant: volume-data-survives-restart seed=2296761390421922755 status=pass tick=1 host=host-0 digest=be5d92ebd48636da801504312264aae4399aaed3896f3594e1666f3ea4786cf4
invariant: volume-no-drain-failure-charges-budget seed=2296761390421922755 status=pass tick=1 host=host-0 digest=79978fdbc1fd0791f7010b9ea7871335998b528b61d25081e8f7cbc3213d741e
invariant: sim-observation-lww-converges seed=9022060155673695454 status=pass tick=1 host=cluster digest=eb6f84577769c08fca9bd491698832400690b2cdc23f93bdc8b4372945191a63
invariant: replay-equivalence-provision-record seed=9022060155673695454 status=pass tick=24 host=host-0 digest=78011e48182435688ffa503cfe4dc705a870f4230bf7b5cc388cf2a565064883
invariant: write-through-ordering seed=9022060155673695454 status=pass tick=1 host=host-0 digest=fc7d411ffccf70628bd9014f86a71ff8b10e65c188b45830d86cf52646d3ac8d
invariant: hydrator-eventually-converges seed=9022060155673695454 status=pass tick=2 host=host-0 digest=d19755f548e22fcae21e07d69a50a34fba557488ea1e0f027212b7484c9ed312
invariant: exit-event-observable-outcome seed=9022060155673695454 status=pass tick=1 host=host-0 digest=2cb2e13e2ca2abfd03248ed94fb3b9c506fe7232572096e722fda77acdcea623
invariant: terminal-contention-converges seed=9022060155673695454 status=pass tick=1 host=host-0 digest=7ff8da2a037908907d06d78df0ce47279a5028b4191c6a687e39cba6215128ef
invariant: workload-gc-orphan-converges seed=9022060155673695454 status=pass tick=1 host=host-0 digest=342fb70a1456b83a608a7c8a0e93d481ff23051d64c073ed281df0f7aca53c56
invariant: workload-gc-resubmit-creates-fresh seed=9022060155673695454 status=pass tick=1 host=host-0 digest=fdc9d0bf2de97a17557d3c6003e316dbc515a348def95f18cd79ab2f509e25ae
invariant: workflow-journal-write-ordering seed=9022060155673695454 status=pass tick=4 host=host-0 digest=de23b61297fa5ac00386857d0c53b7206be80ddb98bc53dac22c37d289cff268
invariant: workflow-exactly-once-effect-on-resume seed=9022060155673695454 status=pass tick=8 host=host-0 digest=d03750ddd862b3b0cf3d9bf57d4cb6676da7ba7c0cb632e3be642b8a3d451780
invariant: workflow-budget-exhaustion-mints-terminal seed=9022060155673695454 status=pass tick=7 host=host-0 digest=f0ce3a6ae3e211a6d0a51fcc766473be17181a0b618fac877b3907a437785482
invariant: workflow-per-step-retry-policy-governs-redrive seed=9022060155673695454 status=pass tick=5 host=host-0 digest=29e6b011caa9c9ef2baa69eddc6c6a14b458f2d3cc5a43248840eafa465240c2
invariant: svid-running-set-holds-valid-svid seed=9022060155673695454 status=pass tick=1 host=host-0 digest=4d5299240648907254ee9e0022fd9bb48873e99c16abc3d70f74a7d7d4de8c92
invariant: vm-reclamation-converges seed=9022060155673695454 status=pass tick=2 host=host-0 digest=1f98d82a77bd102ab6b9202996de804b5c0f36ea4883d45d5591aebef0df0fcc
invariant: gateway-application-generation-lifecycle-is-safe seed=9022060155673695454 status=pass tick=1 host=gateway-node digest=347b56bf5a48508562c83b2b9dff5454f80575ab6d2a484cff8f27177c83287a
invariant: gateway-application-shutdown-converges seed=9022060155673695454 status=pass tick=1 host=gateway-node digest=dd2a49268bed8ab2bbcea18ff4e5b0b2997a2f1ac2f75d55638db303893cfcd6
invariant: volume-single-writer seed=9022060155673695454 status=pass tick=1 host=host-0 digest=8e34f1178f72a27ff5c3db4bfa5e979576c45705867f22e14e2c2d90a8e13ccd
invariant: volume-data-survives-restart seed=9022060155673695454 status=pass tick=1 host=host-0 digest=d8b1e468ed81d2c2bd93e4fc731824b6f6c7e308a06ac1072a5eefeaa649c3f5
invariant: volume-no-drain-failure-charges-budget seed=9022060155673695454 status=pass tick=1 host=host-0 digest=61cf8de8572388506cda9055c24fcbf17cea95d382b7c4a8fbd66124426800dd
invariant: sim-observation-lww-converges seed=13499614055215882408 status=pass tick=1 host=cluster digest=07b91be0602f7a0d0ea2b0f863b7f72dc7cc5621c2c4940e765a3785a36ae528
invariant: replay-equivalence-provision-record seed=13499614055215882408 status=pass tick=82 host=host-0 digest=e183e8e0c7065b1d39bb7fe02610cde0d9950486048754f065a7d4686df1d1af
invariant: write-through-ordering seed=13499614055215882408 status=pass tick=1 host=host-0 digest=1124899fc14ddf64b19617c659a53e258579a6509e95eb5e0cefeaa9ba9adda1
invariant: hydrator-eventually-converges seed=13499614055215882408 status=pass tick=2 host=host-0 digest=6b6a5ea90a321e4b6be90d754c6455365da3b92a47d44b8e39b0766c561611eb
invariant: exit-event-observable-outcome seed=13499614055215882408 status=pass tick=1 host=host-0 digest=6291234c03b5cf43c0016b9fd431cad8971fff134791966a8a8c8c917a71c1f6
invariant: terminal-contention-converges seed=13499614055215882408 status=pass tick=1 host=host-0 digest=277578d04f4e5c74872f687610253cadecd268f2e20377eb7b9701357e3052bd
invariant: workload-gc-orphan-converges seed=13499614055215882408 status=pass tick=1 host=host-0 digest=d39602210c992cca9428baec2bc77ef8e91529cbc2e6c2e0c428b2633319eb8c
invariant: workload-gc-resubmit-creates-fresh seed=13499614055215882408 status=pass tick=1 host=host-0 digest=cfde7f8e74f691d5e9a38fcc6d5159bdda9c90dec0e0a9eaaebee3c7c2347956
invariant: workflow-journal-write-ordering seed=13499614055215882408 status=pass tick=11 host=host-0 digest=a7de0964482e0596a6d82ce9de9c8c97c072676730c558608bb0b1ed6767da3c
invariant: workflow-exactly-once-effect-on-resume seed=13499614055215882408 status=pass tick=5 host=host-0 digest=d53c9fdbe29bf886ddf2c4922e0ecf8c879ea7c8bef7cf2d8991a6646dc027e8
invariant: workflow-budget-exhaustion-mints-terminal seed=13499614055215882408 status=pass tick=7 host=host-0 digest=4a65627e444439a519bae64d92fad782d4c633f82add44f69df145bb6a34dc0b
invariant: workflow-per-step-retry-policy-governs-redrive seed=13499614055215882408 status=pass tick=9 host=host-0 digest=2d89e80b6ae20965bec01fc8ad26af4c0e8269f14ff89452bd4d5c5d787c1050
invariant: svid-running-set-holds-valid-svid seed=13499614055215882408 status=pass tick=1 host=host-0 digest=7e2570acb9aa545c01717b7588bb73a100c3372520e3e3f68c30ae810c5ce4c0
invariant: vm-reclamation-converges seed=13499614055215882408 status=pass tick=1 host=host-0 digest=de557e4be8b33664bbbdf885d6c7188afff08c322877aa038f702ebd97065d88
invariant: gateway-application-generation-lifecycle-is-safe seed=13499614055215882408 status=pass tick=1 host=gateway-node digest=382886a738c5a351f2879ac2ec4990df517f22df9f267c85180978f19facbc9b
invariant: gateway-application-shutdown-converges seed=13499614055215882408 status=pass tick=1 host=gateway-node digest=24363b9cafd1128c57268d7d765b6f59b52c34aab929a2869df1b7c21eaa7807
invariant: volume-single-writer seed=13499614055215882408 status=pass tick=1 host=host-0 digest=1cdb9e5fc928a9f803bfb24f3ca4193d0dbd174fb685a7ab091e82d2ee334751
invariant: volume-data-survives-restart seed=13499614055215882408 status=pass tick=1 host=host-0 digest=0df44451a923c1da89c60ab295a07a003483ed0e47247a0df6301c9cbf8a5801
invariant: volume-no-drain-failure-charges-budget seed=13499614055215882408 status=pass tick=1 host=host-0 digest=b45ff1ef3bb919d7738ad27e72145034cb2961ee6a5ae44a911647588a7e7490
invariant: sim-observation-lww-converges seed=5272202428747571608 status=pass tick=1 host=cluster digest=ad55ed37e8b1b6f7ab2b6590683d6481940e9fdf02757eb91be165ec6d31604b
invariant: replay-equivalence-provision-record seed=5272202428747571608 status=pass tick=47 host=host-0 digest=620db5a3e8f7117ac7785685664e010b143bc77be59b4169462ac11416de6f10
invariant: write-through-ordering seed=5272202428747571608 status=pass tick=1 host=host-0 digest=26ca079515e6afe1201c2cdf55f06b56f718bca0472096dc3dd23f70bcee9347
invariant: hydrator-eventually-converges seed=5272202428747571608 status=pass tick=1 host=host-0 digest=77109172ec472844826ad03c301256b7771b2ea63e1ef9f52162f8e7d1c30734
invariant: exit-event-observable-outcome seed=5272202428747571608 status=pass tick=1 host=host-0 digest=0f49bd02101fea4bf971fb8fd7b894dc32af7e145eb7ffb427f6f87d330989f4
invariant: terminal-contention-converges seed=5272202428747571608 status=pass tick=1 host=host-0 digest=710514d0dfe4b8a3efb405ddec263cab6a2075073fe8f584820fd988b4be2013
invariant: workload-gc-orphan-converges seed=5272202428747571608 status=pass tick=1 host=host-0 digest=e105d94bd2147c80463f2af1603e9ae105ffbe3ea75f53ec201c1b2d47af5d49
invariant: workload-gc-resubmit-creates-fresh seed=5272202428747571608 status=pass tick=1 host=host-0 digest=11bd8425e9b22bacc2b801b3d0fc6cf9cdeb5f2c7af58c778406276a02fc921c
invariant: workflow-journal-write-ordering seed=5272202428747571608 status=pass tick=2 host=host-0 digest=895df5ea5285057b097f4ed5dd7d6ca9505f9bad3e3a79360674cf661368ce23
invariant: workflow-exactly-once-effect-on-resume seed=5272202428747571608 status=pass tick=1 host=host-0 digest=43db02a490dfbda10ec620d0044e8b0c94775aac697a35297d81abfe3201d202
invariant: workflow-budget-exhaustion-mints-terminal seed=5272202428747571608 status=pass tick=7 host=host-0 digest=1291abd97e37d353f0c15156b49318778b231b63f0ee633780cf8ea548c31c66
invariant: workflow-per-step-retry-policy-governs-redrive seed=5272202428747571608 status=pass tick=2 host=host-0 digest=bd8fd32e12212a710d703977969a42f188de2f72a6bde5fbf77e63b36e9b8c8c
invariant: svid-running-set-holds-valid-svid seed=5272202428747571608 status=pass tick=1 host=host-0 digest=fb5c86faff252009e14ed8785fd4946f21adff64d0b634dd0f55dfac4dbeb3dd
invariant: vm-reclamation-converges seed=5272202428747571608 status=pass tick=2 host=host-0 digest=a185edbf9a0ace31993ffbf1a88a4b8f1efdcaa4081fd770fef3ff4d09fcfe47
invariant: gateway-application-generation-lifecycle-is-safe seed=5272202428747571608 status=pass tick=1 host=gateway-node digest=9933a9426bb3c2968aa49624ae54bfa324b59bfddfcf17324faeb5e217cc6297
invariant: gateway-application-shutdown-converges seed=5272202428747571608 status=pass tick=1 host=gateway-node digest=119436df82fb0d9885d813664c1490fbd7d6e6a23251a60956f2e83434c399b9
invariant: volume-single-writer seed=5272202428747571608 status=pass tick=1 host=host-0 digest=3183633000d7599dce7fe067f7ea1d1f7b7984f4d419f9c76d975106192c39af
invariant: volume-data-survives-restart seed=5272202428747571608 status=pass tick=1 host=host-0 digest=92d6a98f43dff79757341269227be1cfba97bc67195e427232148454b4bf9565
invariant: volume-no-drain-failure-charges-budget seed=5272202428747571608 status=pass tick=1 host=host-0 digest=c4dd2f2141fe48da03ef7f4dc863972c287038dd63f235040a59c180c60db042
invariant: sim-observation-lww-converges seed=9910789038916421109 status=pass tick=1 host=cluster digest=2bb98cb7a17800a36d4c9878228c3b7418a5b7a255433f236432ada520dc23f4
invariant: replay-equivalence-provision-record seed=9910789038916421109 status=pass tick=54 host=host-0 digest=1b5fbce81b0a4e53020b9aa60f738420fc57de05dcac51ebc49b993180701d06
invariant: write-through-ordering seed=9910789038916421109 status=pass tick=1 host=host-0 digest=9c7d5c2c66c95ec847fb19a07eefa61d4a3e0cf693158c1b1160b7a485d29741
invariant: hydrator-eventually-converges seed=9910789038916421109 status=pass tick=1 host=host-0 digest=ee849ec4d01292d0bb258567db61210aafe5227f9d17ae5475e4caf653dad3b7
invariant: exit-event-observable-outcome seed=9910789038916421109 status=pass tick=4 host=host-0 digest=cd205871f779d24e5b2ac0e7dc4064af0572113436c22d48d671db67266ac80f
invariant: terminal-contention-converges seed=9910789038916421109 status=pass tick=2 host=host-0 digest=878a91d1c189c234e028c3981ad9ab94afafa5c62a0fe622f11e379c448b6877
invariant: workload-gc-orphan-converges seed=9910789038916421109 status=pass tick=1 host=host-0 digest=442a2c26e9a41ddac9c5440b9a14ea9e88cc95c7ab0fa2cb989ff4f0cc8c278c
invariant: workload-gc-resubmit-creates-fresh seed=9910789038916421109 status=pass tick=1 host=host-0 digest=9b9362092c7c9122b033038cda96d30b56c52e5272deff80322ca99b3525c4f4
invariant: workflow-journal-write-ordering seed=9910789038916421109 status=pass tick=4 host=host-0 digest=dfa14bc427452f34569bfa5ba379655b1b111d6340bc9dab141864de4e227380
invariant: workflow-exactly-once-effect-on-resume seed=9910789038916421109 status=pass tick=1 host=host-0 digest=30e311377489586012204d6f9f4b36ee74e949d38f3f1a694d9ee33a7c9dddc3
invariant: workflow-budget-exhaustion-mints-terminal seed=9910789038916421109 status=pass tick=7 host=host-0 digest=292a665bc41ad3bf43d923b05ee2988294b82cc66f9e6fd88bcce4fec64350f0
invariant: workflow-per-step-retry-policy-governs-redrive seed=9910789038916421109 status=pass tick=3 host=host-0 digest=e570967635fe8743a320657b73521be28bec8fc212bc93f33613c06a35123d96
invariant: svid-running-set-holds-valid-svid seed=9910789038916421109 status=pass tick=1 host=host-0 digest=62909771b52cbaa8c45a1d164c1a36ec80cf6ca76cf3483d0954317014c48dd9
invariant: vm-reclamation-converges seed=9910789038916421109 status=pass tick=2 host=host-0 digest=3c7cf01f316dc53228892635b0ee404abda4cce548cb6878ff9e8daaeae181f7
invariant: gateway-application-generation-lifecycle-is-safe seed=9910789038916421109 status=pass tick=1 host=gateway-node digest=77fa731d017c297e6aa106dd9f032a5f2468096044f2fe60be8de475db43992b
invariant: gateway-application-shutdown-converges seed=9910789038916421109 status=pass tick=1 host=gateway-node digest=1cbe93877b8e5f041cba3bd1c135590a9208f5c6508a500abda4c2b334e38a17
invariant: volume-single-writer seed=9910789038916421109 status=pass tick=1 host=host-0 digest=abb95f55648650d0d9d5fddf3e099b83b7c07d6c749f81e93077c1a8fc291498
invariant: volume-data-survives-restart seed=9910789038916421109 status=pass tick=1 host=host-0 digest=ebfc9e4c8fb2885b905de1b39200c318f7c1e793c22a847d34bf3f9374aaabe9
invariant: volume-no-drain-failure-charges-budget seed=9910789038916421109 status=pass tick=1 host=host-0 digest=3b4e604a5b4d563206e2cc21f122cf5747818c2723c4cb68df6123c2319cafb7
invariant: sim-observation-lww-converges seed=16608857628941931393 status=pass tick=1 host=cluster digest=d720e983d2dbec00a4d1dfc5c980cbfd73387bb9284bca084f1b63aed817a697
invariant: replay-equivalence-provision-record seed=16608857628941931393 status=pass tick=10 host=host-0 digest=19b0c10f286aa6b56c4094cbb3bf8d2646c61ca8ff2b0c666960a8def4d49b72
invariant: write-through-ordering seed=16608857628941931393 status=pass tick=1 host=host-0 digest=70598f4e3b5f4dffe93a70263180163e674be4116244115a51b0f160ff9cb0f5
invariant: hydrator-eventually-converges seed=16608857628941931393 status=pass tick=1 host=host-0 digest=e99c45cbfec7086334faf45701da5fc133fd1974e73aed911f6c5ae58117221f
invariant: exit-event-observable-outcome seed=16608857628941931393 status=pass tick=1 host=host-0 digest=0d2f2c8c93bd32f1f345cd299253f1c6391c95c78a9504c5c82ee2a2d76795b4
invariant: terminal-contention-converges seed=16608857628941931393 status=pass tick=1 host=host-0 digest=aac097cef97b902f569570da8bfd48c5d6f79f4b2a3007435eaf19d0f45775de
invariant: workload-gc-orphan-converges seed=16608857628941931393 status=pass tick=1 host=host-0 digest=8854587fea48db88caef964648c6380d4e5e8f118c31c2225bb1b6c85c711193
invariant: workload-gc-resubmit-creates-fresh seed=16608857628941931393 status=pass tick=1 host=host-0 digest=13512112803bce8b87e081e4a4fad1e9c419a4566d43476d7840b0189c402e0a
invariant: workflow-journal-write-ordering seed=16608857628941931393 status=pass tick=1 host=host-0 digest=93caedae668521140a6b24715b5e59553820c5330a5cd138a7f1100f0621c450
invariant: workflow-exactly-once-effect-on-resume seed=16608857628941931393 status=pass tick=1 host=host-0 digest=8014a3e56616979c92f3eec40781549d8f1d399874b76af35965ed606c86b01f
invariant: workflow-budget-exhaustion-mints-terminal seed=16608857628941931393 status=pass tick=7 host=host-0 digest=435f302292c9f02f610c1f6e6efac2a958fff9b5925b50a2b032487e9dfd1ee2
invariant: workflow-per-step-retry-policy-governs-redrive seed=16608857628941931393 status=pass tick=9 host=host-0 digest=67654b1fcb2321a0a506dd268d3cf88dee25d9d3b6c2e5e04321cdd7a78ff4d3
invariant: svid-running-set-holds-valid-svid seed=16608857628941931393 status=pass tick=1 host=host-0 digest=69c7bcec40c6a3f7869f10948a22987755fe7c8c3ebf163f9b69c7c301a18948
invariant: vm-reclamation-converges seed=16608857628941931393 status=pass tick=1 host=host-0 digest=6364737b80f5f0e23b2f9285472a257d194504b4486411c2a63709e479aba737
invariant: gateway-application-generation-lifecycle-is-safe seed=16608857628941931393 status=pass tick=1 host=gateway-node digest=f3e44120f5f12070efc53969f4d8c8713d7b63616390725e9724e035d857a3d1
invariant: gateway-application-shutdown-converges seed=16608857628941931393 status=pass tick=1 host=gateway-node digest=210a60b86bd5521fdb469128b90324da58dadf3844b8b59374746754d1cc7a11
invariant: volume-single-writer seed=16608857628941931393 status=pass tick=1 host=host-0 digest=840bedaeeca6ba47f9d24198f02209977d5f46e4b3e5c7c4a9ec06cf77163b51
invariant: volume-data-survives-restart seed=16608857628941931393 status=pass tick=1 host=host-0 digest=85bd3043ef62d1662441c8205ba14589cea96d6d84922d3806556d2a79fea2e0
invariant: volume-no-drain-failure-charges-budget seed=16608857628941931393 status=pass tick=1 host=host-0 digest=068368bc989410f90045909632f86ee585aabe73542efddc1883c70ec048d033
invariant: sim-observation-lww-converges seed=12836180941971665845 status=pass tick=1 host=cluster digest=48fcace51157df05c3f07989c74d3b4539e942042e4e0b212446092fc07d0793
invariant: replay-equivalence-provision-record seed=12836180941971665845 status=pass tick=18 host=host-0 digest=dc36501f2fa6073938293babcce70af2b394b7009afec710505a0d3cc24be5aa
invariant: write-through-ordering seed=12836180941971665845 status=pass tick=1 host=host-0 digest=4d592d3616b7cde48239c3673947dab4449069bc9ec0197e3b2d215a17760216
invariant: hydrator-eventually-converges seed=12836180941971665845 status=pass tick=2 host=host-0 digest=614e53df39956ef8d42b7680862b0f4f6e8cd80992c8530da373216900f9cf57
invariant: exit-event-observable-outcome seed=12836180941971665845 status=pass tick=1 host=host-0 digest=47ddb1a5dd4cb8b30e0c388c5d373598304eeb19d4968cc98127e3a6a69b2001
invariant: terminal-contention-converges seed=12836180941971665845 status=pass tick=2 host=host-0 digest=20e4d25d6fffd9d37863c361a680d75cc8402377ea8c16892288cfa211732ea5
invariant: workload-gc-orphan-converges seed=12836180941971665845 status=pass tick=1 host=host-0 digest=905b4b4765e5d6bbf0226e02b4272466bb9d07c8934ffc1cd6dce397fab768b2
invariant: workload-gc-resubmit-creates-fresh seed=12836180941971665845 status=pass tick=1 host=host-0 digest=eb1939d3e145d83d6c4c7ca38a0cd7767adf419d0af3061ebd86a6484bb4e028
invariant: workflow-journal-write-ordering seed=12836180941971665845 status=pass tick=8 host=host-0 digest=26a5e1ef854ed9fa3767fd2f0427309022a4eaeb9b387b5ddc88c3e57fd9296e
invariant: workflow-exactly-once-effect-on-resume seed=12836180941971665845 status=pass tick=1 host=host-0 digest=566988df9243857dd6ea4f6cf64e28ff6f974fd782bdc207c7edbd830c5c06a9
invariant: workflow-budget-exhaustion-mints-terminal seed=12836180941971665845 status=pass tick=7 host=host-0 digest=bcb8de37976743001d858fe58b0a06b2b7034c0e9fcc81dced45bf26624d53e1
invariant: workflow-per-step-retry-policy-governs-redrive seed=12836180941971665845 status=pass tick=1 host=host-0 digest=7c08a8eb4697ba1c799c155f77a43c095505d7baf482c2f90dcbb6ce6f1c4e26
invariant: svid-running-set-holds-valid-svid seed=12836180941971665845 status=pass tick=13 host=host-0 digest=04dfac69c7cda871edd37b464ff6bde0c95d641172c139453a12cd4c23bc1d87
invariant: vm-reclamation-converges seed=12836180941971665845 status=pass tick=2 host=host-0 digest=78ad3e19b3c992cf9c28495d3e64fb31e7cdcfd85a27886547d58388fccc125e
invariant: gateway-application-generation-lifecycle-is-safe seed=12836180941971665845 status=pass tick=1 host=gateway-node digest=044b37f476a970c72f3010a95e991888273e54ff62be2d3d83a4789bda8fa33d
invariant: gateway-application-shutdown-converges seed=12836180941971665845 status=pass tick=11 host=gateway-node digest=f30cfe7f0abd221999d4ad7fb57f9c181c42e84ee121da3e5e53c39dc32c19ce
invariant: volume-single-writer seed=12836180941971665845 status=pass tick=1 host=host-0 digest=b7e71ea6e8667e2f8ce73a3bafe5ba6c7940d03cd2d54ed335579a1454bcf4ce
invariant: volume-data-survives-restart seed=12836180941971665845 status=pass tick=1 host=host-0 digest=3a17c6a391981e30d91c94a4f53d7f36473d44193a1b97208fc326698b71629c
invariant: volume-no-drain-failure-charges-budget seed=12836180941971665845 status=pass tick=1 host=host-0 digest=0d2a010f26f036ce7052a59c0986987c7c335bfbc122e99f6decf02c352d968b
invariant: sim-observation-lww-converges seed=11187838141506798134 status=pass tick=1 host=cluster digest=75ae53ed93a5e95b7d1514d8a706070c2f5ee065d6847ca91d84cfa5e7d51b9c
invariant: replay-equivalence-provision-record seed=11187838141506798134 status=pass tick=81 host=host-0 digest=fe31dcc2f6518fae9b0df095ba7a8b5036d7591f96beefd6c984b915877a3a66
invariant: write-through-ordering seed=11187838141506798134 status=pass tick=1 host=host-0 digest=d9683f02a563aa92f6aecf8a66fc9d1d0b946da63140c71907d5e05e2032395d
invariant: hydrator-eventually-converges seed=11187838141506798134 status=pass tick=2 host=host-0 digest=9d3dca5c33cfa3b2422befc039ad31e13d35c681c358c9d3cb0a853247ab34eb
invariant: exit-event-observable-outcome seed=11187838141506798134 status=pass tick=1 host=host-0 digest=6e055716dafd94c25c1a555dcdb957daaa21d449c10f63af09b7125910a9a507
invariant: terminal-contention-converges seed=11187838141506798134 status=pass tick=1 host=host-0 digest=6bc1c334b37e47991b1776fdff90927773681a05ef2d918b2a4f4cfa3eb0002f
invariant: workload-gc-orphan-converges seed=11187838141506798134 status=pass tick=1 host=host-0 digest=1d3e125243c4a8012bbb128f6702b8ea18f482b91814499b47bdfbc410797a04
invariant: workload-gc-resubmit-creates-fresh seed=11187838141506798134 status=pass tick=1 host=host-0 digest=788b78773ca3d7eb5dcbb73f88c6960759d97d10a36dbf6efafbdca994d7f6ed
invariant: workflow-journal-write-ordering seed=11187838141506798134 status=pass tick=4 host=host-0 digest=67961ad25f43d3f12fc510a08237a51e862219cfa5987a7f2b54ded1df858582
invariant: workflow-exactly-once-effect-on-resume seed=11187838141506798134 status=pass tick=3 host=host-0 digest=2c27c568d1925c8448828d07150e36512537b62eee51b534853e3d101c7ff396
invariant: workflow-budget-exhaustion-mints-terminal seed=11187838141506798134 status=pass tick=7 host=host-0 digest=aa00940158e589e77a11fa7a61033feaf92a3a4accf7b61b3aa6b36dbbfeefb7
invariant: workflow-per-step-retry-policy-governs-redrive seed=11187838141506798134 status=pass tick=11 host=host-0 digest=16ec97a04c2393889752ec7775b3d4eb1c74be5b6992f87f3fc08976bc89252a
invariant: svid-running-set-holds-valid-svid seed=11187838141506798134 status=pass tick=1 host=host-0 digest=05591fe6a5b04c05424331958358f96a06e21bed328e0a83a0998ea0f1eafb65
invariant: vm-reclamation-converges seed=11187838141506798134 status=pass tick=2 host=host-0 digest=c6ff2e2545f07e3bad5535ac0a61a19dc814ad427a0c52ce2de0f26b0580776d
invariant: gateway-application-generation-lifecycle-is-safe seed=11187838141506798134 status=pass tick=1 host=gateway-node digest=445eb86d6d42f8349982cc07842acecbcadcaa36ef333c82fed1c21c6b2c69dd
invariant: gateway-application-shutdown-converges seed=11187838141506798134 status=pass tick=1 host=gateway-node digest=c197a3d7d090cc27bddc1e7640a12a0b094e99868baacaefc5454cec57d5e4d1
invariant: volume-single-writer seed=11187838141506798134 status=pass tick=1 host=host-0 digest=4a07783bb80e256a1b4b5fe1cfbb3c7323307e2c859982d928b4ad55b64729df
invariant: volume-data-survives-restart seed=11187838141506798134 status=pass tick=1 host=host-0 digest=bac3fb4c42e2c1456c5d424dc7b00e427c2e66edf5a24987f4ce3282114d4022
invariant: volume-no-drain-failure-charges-budget seed=11187838141506798134 status=pass tick=1 host=host-0 digest=b68105dafcc6b563aa70697cc61dd23d305a2475a43513a94918ee4f59b964b7
invariant: sim-observation-lww-converges seed=1910125987117798137 status=pass tick=1 host=cluster digest=92cace4dc35c20cbe7c90a6b7e7e24f6cd152838b7d97c9bf7710292e91cf4f6
invariant: replay-equivalence-provision-record seed=1910125987117798137 status=pass tick=29 host=host-0 digest=298fac98d81b59909abf789dc5ce5e565a8b8def921e97ce250c4844bbf1272d
invariant: write-through-ordering seed=1910125987117798137 status=pass tick=1 host=host-0 digest=030b247ccec87a6cb5ddfeb11d3ca7c2369f29c6c341c9b9e415775596e5efa1
invariant: hydrator-eventually-converges seed=1910125987117798137 status=pass tick=1 host=host-0 digest=43dc5c49f15bdc1c7eed97fb94897ad8acb63b4c6e6ab5a1d421931463a09311
invariant: exit-event-observable-outcome seed=1910125987117798137 status=pass tick=1 host=host-0 digest=8a839b87ab84cade08aeb74a7c802bf90fbd78d63df00c371dacfe27e50bb7b5
invariant: terminal-contention-converges seed=1910125987117798137 status=pass tick=1 host=host-0 digest=19ac42611d118933ce59e259a23f3ae53aa00e1282182bb76bb2530f82c389f3
invariant: workload-gc-orphan-converges seed=1910125987117798137 status=pass tick=1 host=host-0 digest=34b398a80a585f4bfc0f12f4effebf81b7b86f7f1529e73e73ce29049dda5e60
invariant: workload-gc-resubmit-creates-fresh seed=1910125987117798137 status=pass tick=1 host=host-0 digest=9815c33f31eab0c23aa3f00c6ee69c18fa5c16d2a82398684ee5c509b558194d
invariant: workflow-journal-write-ordering seed=1910125987117798137 status=pass tick=12 host=host-0 digest=cd7c127d0dd0767216c430d12b575f876e8add4970d6370605a12c8a5250b6a7
invariant: workflow-exactly-once-effect-on-resume seed=1910125987117798137 status=pass tick=1 host=host-0 digest=2ebd7504f4b502b17e4994bf6a74b6523463719effdbc21e845280a23c8e0794
invariant: workflow-budget-exhaustion-mints-terminal seed=1910125987117798137 status=pass tick=7 host=host-0 digest=4a891095a865d17dda4c2773971af22c3757aec27c92cf98d3a5e70e3800509f
invariant: workflow-per-step-retry-policy-governs-redrive seed=1910125987117798137 status=pass tick=5 host=host-0 digest=93bced32b027018f78fe916119050cecf27ff19a595b10c9b33a3c662494c523
invariant: svid-running-set-holds-valid-svid seed=1910125987117798137 status=pass tick=1 host=host-0 digest=1346de0185c9605c5496498b5d09b7f5fee51a1006512e3ae56631d8253b3c60
invariant: vm-reclamation-converges seed=1910125987117798137 status=pass tick=1 host=host-0 digest=408e81256889f3728d3228d16286665bac20d793de256a22c51f436ce9f2f6ce
invariant: gateway-application-generation-lifecycle-is-safe seed=1910125987117798137 status=pass tick=1 host=gateway-node digest=e0c2db43e0824e6b6bd48815a14a5d7333dff3c579ecc3d4c0f3ff9bac2f7765
invariant: gateway-application-shutdown-converges seed=1910125987117798137 status=pass tick=1 host=gateway-node digest=bae81c0b265370b233d5bf07d5d8f93254644322a7ecee0914e4c3301b1397d7
invariant: volume-single-writer seed=1910125987117798137 status=pass tick=1 host=host-0 digest=5a7374f414618626a32f988c643fe17c334f6900fe917c5b85719011a118d505
invariant: volume-data-survives-restart seed=1910125987117798137 status=pass tick=1 host=host-0 digest=4e03327d7720eca1cdf235c8b83e387f9c16a5fa85cf1794190267d5c754e237
invariant: volume-no-drain-failure-charges-budget seed=1910125987117798137 status=pass tick=1 host=host-0 digest=259e04037c69996606a1b2da9ec05b645560f0b863e06010934552bc28e75a8b
invariant: sim-observation-lww-converges seed=12115372229597993280 status=pass tick=1 host=cluster digest=331a5bc00dbba516ab61c5cbd84f8be8000211db71559a1ed2a7127820bb0491
invariant: replay-equivalence-provision-record seed=12115372229597993280 status=pass tick=19 host=host-0 digest=0270c82946b2e1f118b5379f8593c360fc324938c3e8b88768764aa2bf69ea87
invariant: write-through-ordering seed=12115372229597993280 status=pass tick=1 host=host-0 digest=ab902dfb9be48727fb3eaab6e1e7df47b09edbd21ea3ec15268553f1beb5c52b
invariant: hydrator-eventually-converges seed=12115372229597993280 status=pass tick=2 host=host-0 digest=3404a0ddfe46689cfbe7bf2575e1559998cd1878475e293b3c0622b929f87f62
invariant: exit-event-observable-outcome seed=12115372229597993280 status=pass tick=1 host=host-0 digest=f7ce005bab9f6c8ba228ee96603f6c3ba5a7736a1582221223f53e4c4ae4afdf
invariant: terminal-contention-converges seed=12115372229597993280 status=pass tick=1 host=host-0 digest=6ba0a2ec669b4a502921680ec7769ec1de4e32c417d69857e59f885597f36cf5
invariant: workload-gc-orphan-converges seed=12115372229597993280 status=pass tick=1 host=host-0 digest=e48f82fca08bb08d64e0cfb07df436746af9682fdba6afb550634f84f1a2cbfd
invariant: workload-gc-resubmit-creates-fresh seed=12115372229597993280 status=pass tick=1 host=host-0 digest=2347733965c1e3d02cf3d18ee0cbaf63ac45f4a774bae35f9f9d2599affbd243
invariant: workflow-journal-write-ordering seed=12115372229597993280 status=pass tick=1 host=host-0 digest=dca496ad91d62a4ea7ec71c91710f491390e7628454e872498d5c05d2a80d63c
invariant: workflow-exactly-once-effect-on-resume seed=12115372229597993280 status=pass tick=1 host=host-0 digest=a86496ea47454edaf040ee069f4b5054c5e9b57b508738d2e9544aae919bc4a1
invariant: workflow-budget-exhaustion-mints-terminal seed=12115372229597993280 status=pass tick=7 host=host-0 digest=b85ceca398881830fa53c015312161a1f0a4a328a35885aa31f4faa41d940502
invariant: workflow-per-step-retry-policy-governs-redrive seed=12115372229597993280 status=pass tick=1 host=host-0 digest=e10b4b1c959633a986a516fb49512cdb6fa63901abfe7d6817f8f4c85741e458
invariant: svid-running-set-holds-valid-svid seed=12115372229597993280 status=pass tick=1 host=host-0 digest=69c9e6b3804ae6e85a9a478e94c9d84828b6f3bcf1b0d5f1b53ae3ed6f769390
invariant: vm-reclamation-converges seed=12115372229597993280 status=pass tick=2 host=host-0 digest=3eb80455bfc34947d491bf7008c3cbcf0db075f3cdfbff5715c1a06709023839
invariant: gateway-application-generation-lifecycle-is-safe seed=12115372229597993280 status=pass tick=1 host=gateway-node digest=9e0cd3731740305eb68c242c0128a61182a532f3157935a5fd6172e2727de4df
invariant: gateway-application-shutdown-converges seed=12115372229597993280 status=pass tick=1 host=gateway-node digest=28cb7336cc150f9d23b0294901e9110b8df4cd0e1446c2c1f4bd559ddf1b2e48
invariant: volume-single-writer seed=12115372229597993280 status=pass tick=1 host=host-0 digest=ba05303343df459ef26dbf97827c8d9d9ffe17014bb17a2cc98648946f321a8e
invariant: volume-data-survives-restart seed=12115372229597993280 status=pass tick=1 host=host-0 digest=ffdaafdc1c28fd9f0300a572fbbbe9b3d69efd0f3bf7a9da96ca256ff99d926d
invariant: volume-no-drain-failure-charges-budget seed=12115372229597993280 status=pass tick=1 host=host-0 digest=4ba260a06e031645fcc5a3f2ed184de07004932840d4c75c014b8d774f90bf26
invariant: sim-observation-lww-converges seed=3643088214294155475 status=pass tick=1 host=cluster digest=effb4ceb847fbdb2eca2ae4dd53498885f6265b15aee7d6fe040fd4c0ab1f56f
invariant: replay-equivalence-provision-record seed=3643088214294155475 status=pass tick=39 host=host-0 digest=6d22937e3859af060d0fcd2c54cc00cfe21e86059ffaee965c0cb198161bd215
invariant: write-through-ordering seed=3643088214294155475 status=pass tick=1 host=host-0 digest=b8f9595080662fcfd48bb734b9431cd159f421ad49c672dcacf36a8293f278e8
invariant: hydrator-eventually-converges seed=3643088214294155475 status=pass tick=1 host=host-0 digest=c3ec646c852110542d4908a407c512e3d5a5d8f94291844127b11c2ad98a23b9
invariant: exit-event-observable-outcome seed=3643088214294155475 status=pass tick=1 host=host-0 digest=c1038c293796a6c9060236b220ee0d9eba114be57360606ae788a34ad766137b
invariant: terminal-contention-converges seed=3643088214294155475 status=pass tick=1 host=host-0 digest=c3fe17992a7708a7af3a7d5efc773bc26f7159188c108f461089ae82b532cf20
invariant: workload-gc-orphan-converges seed=3643088214294155475 status=pass tick=1 host=host-0 digest=8ddb0aa5418657fac68624deca961e899388dc7d8732fd381481ef020f4c59e2
invariant: workload-gc-resubmit-creates-fresh seed=3643088214294155475 status=pass tick=1 host=host-0 digest=dafd918bf82477ef65552abe263878a9b1358b3fa6ea00ea860f979e5b51d61f
invariant: workflow-journal-write-ordering seed=3643088214294155475 status=pass tick=11 host=host-0 digest=57768ad7b33ed878856c7640b2b910cf835ec2633ecf74d09aa93c58c4c2a47e
invariant: workflow-exactly-once-effect-on-resume seed=3643088214294155475 status=pass tick=3 host=host-0 digest=be4c91c7fd462cedd1c8efb9b72ec8d3bb76bb69821f4ef6684162b7d296be73
invariant: workflow-budget-exhaustion-mints-terminal seed=3643088214294155475 status=pass tick=5 host=host-0 digest=3c4923a8e0773d3937284fea8172e89f4565a9ae91e7ae0f4970dc66a5f871ad
invariant: workflow-per-step-retry-policy-governs-redrive seed=3643088214294155475 status=pass tick=8 host=host-0 digest=c996980cbee541dc32f0c6629e4316eb1ef4dffc1c734cc5b48e09eebb0d5201
invariant: svid-running-set-holds-valid-svid seed=3643088214294155475 status=pass tick=1 host=host-0 digest=8d13670c8712529637803bcab0ae4683db0d39053f26c264eb095b53edff1ffe
invariant: vm-reclamation-converges seed=3643088214294155475 status=pass tick=2 host=host-0 digest=a430482e3f5c8cc0ee2d84d98747e35dff95d1c27a9226c834bcf07bebcc805a
invariant: gateway-application-generation-lifecycle-is-safe seed=3643088214294155475 status=pass tick=1 host=gateway-node digest=56783219dcde55098b2bdb0ee09f1d6fe5601102dba1db0e4eda753682f546dd
invariant: gateway-application-shutdown-converges seed=3643088214294155475 status=pass tick=1 host=gateway-node digest=5c334dc7da89d095e041d80531e743968fb236813773dec295c3465ac7d241f2
invariant: volume-single-writer seed=3643088214294155475 status=pass tick=1 host=host-0 digest=760262c8317b326636594c0e954496f0a277199273cbaa04d0af4c625916a04e
invariant: volume-data-survives-restart seed=3643088214294155475 status=pass tick=1 host=host-0 digest=69c9925c28b36310d3776fb830bf47983254691d4b4a57932d4383cf96d6c28d
invariant: volume-no-drain-failure-charges-budget seed=3643088214294155475 status=pass tick=1 host=host-0 digest=218273b813201ed2a73aefb8e09cf0d9326f9e840592328f5fcbeb55e3f586af
invariant: sim-observation-lww-converges seed=15524249049032235228 status=pass tick=1 host=cluster digest=f25ba19d74fc04b6fbd7e155fb1bd6bfa01f53bcd84025cee0a85d883e97d6c2
invariant: replay-equivalence-provision-record seed=15524249049032235228 status=pass tick=3 host=host-0 digest=886e0caccb6c1ff637fdd33d912ab1dda1289175d5ef2f759c9f1ece107902e7
invariant: write-through-ordering seed=15524249049032235228 status=pass tick=1 host=host-0 digest=32a29517f48750bed8368ac7d9005789da1ad46ac36f85bb045587fcf26b8c12
invariant: hydrator-eventually-converges seed=15524249049032235228 status=pass tick=1 host=host-0 digest=405712e5542dac366489982e0b67958f10cd4771d099f8e0fa3936f3aa5a0099
invariant: exit-event-observable-outcome seed=15524249049032235228 status=pass tick=1 host=host-0 digest=1d0683bdc7414cf45ee74c5967556979fedc465701509aa3f135a970381765be
invariant: terminal-contention-converges seed=15524249049032235228 status=pass tick=2 host=host-0 digest=8dd439f1f066cb0577e00283bf63269e6689c75966fa9cf7e460704e8d160090
invariant: workload-gc-orphan-converges seed=15524249049032235228 status=pass tick=1 host=host-0 digest=b97438ba9c23d372b0f6055270d4ac0753a8e2f892c31e2eeb3b04faa925d382
invariant: workload-gc-resubmit-creates-fresh seed=15524249049032235228 status=pass tick=1 host=host-0 digest=ec79c8bda13a51bce8f16d8c38df107cace6f13fa7e29efe16a63d7cb0d6d41e
invariant: workflow-journal-write-ordering seed=15524249049032235228 status=pass tick=14 host=host-0 digest=e619ed69db9aeda6a6ebd6fffba871bc678dfdc86a1e4767bfd92d10aef21591
invariant: workflow-exactly-once-effect-on-resume seed=15524249049032235228 status=pass tick=8 host=host-0 digest=d3eb1215fbbf8dd9dfcb4ab6f1679f4ebb9bb9e4d01d9063d102b595c7d2c061
invariant: workflow-budget-exhaustion-mints-terminal seed=15524249049032235228 status=pass tick=7 host=host-0 digest=ad4b507eb529c65033e8d01c74ccf402399c604bca0d3e85ecc0f34819def7b9
invariant: workflow-per-step-retry-policy-governs-redrive seed=15524249049032235228 status=pass tick=5 host=host-0 digest=c7cdcf6f9c40a1a2d5f9cbbd489a8e2025b68d014f324d6b3502552d668f6188
invariant: svid-running-set-holds-valid-svid seed=15524249049032235228 status=pass tick=1 host=host-0 digest=4506e47ba9e1e1ec2ce327311f296ac889aa105e7940623e179d5bc74ba76b56
invariant: vm-reclamation-converges seed=15524249049032235228 status=pass tick=2 host=host-0 digest=f5afd85eb70994938fb933336725cfb72aa3259ba45d0d7bec4d702fb17a0162
invariant: gateway-application-generation-lifecycle-is-safe seed=15524249049032235228 status=pass tick=1 host=gateway-node digest=2e64f85d1cbcb384d2e26f876941b131b98d49ff38df5dfa448270a8a2a0ae58
invariant: gateway-application-shutdown-converges seed=15524249049032235228 status=pass tick=11 host=gateway-node digest=c27701a5cdaa22cb236650d0ec8729ad908df2a532922c802b57bf6b6fecca49
invariant: volume-single-writer seed=15524249049032235228 status=pass tick=1 host=host-0 digest=1ae8556a8a5eb2b452831b30b176a68a25be43ac3e7de659a59c6335bdc209db
invariant: volume-data-survives-restart seed=15524249049032235228 status=pass tick=1 host=host-0 digest=35f2ed0b545850c569e68d9c1645a242725c92e4527250d1bee2303b91a4a56d
invariant: volume-no-drain-failure-charges-budget seed=15524249049032235228 status=pass tick=1 host=host-0 digest=4b1f00f78aa701793f863049c33092bc8db1c9d621c8cf6c3d6e23cda32446a9
quint: volume-single-writer seed=4226787563330345338 not validated: a schedule row the spec has no action for
quint: volume-data-survives-restart seed=4226787563330345338 not validated: a schedule row the spec has no action for
quint: volume-no-drain-failure-charges-budget seed=4226787563330345338 not validated: a schedule row the spec has no action for
quint: volume-single-writer seed=2404306602321833021 not validated: a schedule row the spec has no action for
quint: volume-data-survives-restart seed=2404306602321833021 not validated: a schedule row the spec has no action for
quint: volume-no-drain-failure-charges-budget seed=2404306602321833021 not validated: a schedule row the spec has no action for
quint: volume-single-writer seed=9390952590604219306 not validated: a schedule row the spec has no action for
quint: volume-data-survives-restart seed=9390952590604219306 not validated: a schedule row the spec has no action for
quint: volume-no-drain-failure-charges-budget seed=9390952590604219306 not validated: a schedule row the spec has no action for
quint: volume-data-survives-restart seed=8207805708983203325 not validated: a schedule row the spec has no action for
quint: volume-no-drain-failure-charges-budget seed=8207805708983203325 not validated: a schedule row the spec has no action for
quint: volume-single-writer seed=2296761390421922755 not validated: a schedule row the spec has no action for
quint: volume-data-survives-restart seed=2296761390421922755 not validated: a schedule row the spec has no action for
quint: volume-no-drain-failure-charges-budget seed=2296761390421922755 not validated: a schedule row the spec has no action for
quint: volume-single-writer seed=9022060155673695454 not validated: a schedule row the spec has no action for
quint: volume-data-survives-restart seed=9022060155673695454 not validated: a schedule row the spec has no action for
quint: volume-no-drain-failure-charges-budget seed=9022060155673695454 not validated: a schedule row the spec has no action for
quint: volume-single-writer seed=13499614055215882408 not validated: a schedule row the spec has no action for
quint: volume-data-survives-restart seed=13499614055215882408 not validated: a schedule row the spec has no action for
quint: volume-single-writer seed=5272202428747571608 not validated: a schedule row the spec has no action for
quint: volume-data-survives-restart seed=5272202428747571608 not validated: a schedule row the spec has no action for
quint: volume-single-writer seed=9910789038916421109 not validated: a schedule row the spec has no action for
quint: volume-data-survives-restart seed=9910789038916421109 not validated: a schedule row the spec has no action for
quint: volume-no-drain-failure-charges-budget seed=9910789038916421109 not validated: a schedule row the spec has no action for
quint: volume-single-writer seed=16608857628941931393 not validated: a schedule row the spec has no action for
quint: volume-data-survives-restart seed=16608857628941931393 not validated: a schedule row the spec has no action for
quint: volume-no-drain-failure-charges-budget seed=16608857628941931393 not validated: a schedule row the spec has no action for
quint: volume-single-writer seed=12836180941971665845 not validated: a schedule row the spec has no action for
quint: volume-data-survives-restart seed=12836180941971665845 not validated: a schedule row the spec has no action for
quint: volume-single-writer seed=11187838141506798134 not validated: a schedule row the spec has no action for
quint: volume-data-survives-restart seed=11187838141506798134 not validated: a schedule row the spec has no action for
quint: volume-single-writer seed=1910125987117798137 not validated: a schedule row the spec has no action for
quint: volume-single-writer seed=12115372229597993280 not validated: a schedule row the spec has no action for
quint: volume-data-survives-restart seed=12115372229597993280 not validated: a schedule row the spec has no action for
quint: volume-no-drain-failure-charges-budget seed=12115372229597993280 not validated: a schedule row the spec has no action for
quint: volume-single-writer seed=3643088214294155475 not validated: a schedule row the spec has no action for
quint: volume-data-survives-restart seed=3643088214294155475 not validated: a schedule row the spec has no action for
quint: volume-no-drain-failure-charges-budget seed=3643088214294155475 not validated: a schedule row the spec has no action for
quint: volume-data-survives-restart seed=15524249049032235228 not validated: a schedule row the spec has no action for
quint: volume-no-drain-failure-charges-budget seed=15524249049032235228 not validated: a schedule row the spec has no action for
quint 0.32.0: 40 validated, 40 not validated
dst: 16 seeds x 19 scenarios passed in 68547 ms (sweep root seed=15894198600332770039)
OVERDRIVE_METAL_RUN_COMPLETE run_id=b8b87b8678356749d7faf868 exit_code=0 cause=command_returned
```
