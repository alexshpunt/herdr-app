# Windows PowerShell 5 JSON A/B packet

This packet is for one isolated future check, after a separate authorization. Preparing it does not start or contact Windows. It runs the original `Read-FixtureShared` and candidate `Read-FixtureSharedValue` against synthetic files. The candidate uses the pinned existing Windows Node executable through an isolated test-only launcher; no App, Core, Pi, profile or network service is launched. The actual `shared.json` bytes from the failed Stand run were not retained, so a matching synthetic error does not identify that exact input.

## Seal offline

After the candidate fixture is finalized and reviewed, create a **new**, controller-owned empty-parent packet directory; the output path itself must not exist:

```sh
python3 tools/stand/tests/ps5-json-ab/seal.py --repo "$PWD" --output /tmp/stand-ps5-ab-PACKET
```

The builder copies the original fixture from exact commit `a55763fd7438c24862fa340109d8be9033eedbc8`, the current candidate fixture, and the harness. It prints each SHA-256 and the manifest SHA-256. Record that output as the packet seal and inspect the candidate diff before requesting the slot. The manifest binds all three files. Never silently reseal changed bytes: make a new packet and obtain review for the new seal.

## Single future Windows invocation

Only after the manager authorizes both the slot and the transfer, provide the unchanged packet files at a job-owned directory and an existing, empty, job-owned scratch root. Replace the three placeholders below with their exact authorized values. The one invocation checks the manifest hash and harness hash before executing it; the harness checks both fixture hashes before dot-sourcing them. The expected hashes must come from the recorded controller seal, not from an unverified manifest.

```powershell
powershell.exe -NoProfile -NonInteractive -ExecutionPolicy Bypass -Command '$ErrorActionPreference="Stop"; $p="C:\JOB-OWNED\packet"; $scratch="C:\JOB-OWNED\scratch"; $seal="MANIFEST-SHA256-FROM-CONTROLLER"; if ((Get-FileHash -LiteralPath (Join-Path $p "manifest.json") -Algorithm SHA256).Hash -ine $seal) { throw "Manifest hash mismatch" }; $m=[IO.File]::ReadAllText((Join-Path $p "manifest.json")) | ConvertFrom-Json; if ((Get-FileHash -LiteralPath (Join-Path $p "Invoke-Ab.ps1") -Algorithm SHA256).Hash -ine $m.files."Invoke-Ab.ps1") { throw "Harness hash mismatch" }; & (Join-Path $p "Invoke-Ab.ps1") -Original (Join-Path $p "original.ps1") -OriginalSha256 $m.files."original.ps1" -Candidate (Join-Path $p "candidate.ps1") -CandidateSha256 $m.files."candidate.ps1" -ScratchRoot $scratch; exit $LASTEXITCODE'
```

Capture the complete stdout, stderr and process exit code. The success result is a single JSON record with `outcome=passed`, `stage=complete`, `scratchRemoved=true`, Windows machine/OS/CLR/PowerShell identity, Node path/version/hash, fixture hashes and per-side check results. The Node executable must match SHA-256 `14319838b3f355e0398c13569a90270bce4fc68f25189f58c59b03dadae0e6d5` from the earlier run preflight. It requires the synthetic empty key to produce the original recorded `ConvertFrom-Json` error ID and category. The candidate must retrieve all three requested values, including non-ASCII UTF-8 data, without changing source bytes containing irrelevant empty and case-distinct names and `__type` siblings. It checks an absent key and that an unrepresentable selected value is rejected rather than silently altered. The unrelated siblings are not returned or deserialized into PowerShell objects. Both implementations must reject malformed JSON and retry an actual exclusive-file sharing violation until exhaustion, then read the unlocked file. This does not test a lock that is released midway through the retry window.

A failure produces nonzero exit; after identity/hash validation, the structured record reports which stage failed. Keep the output as evidence. The harness creates one unique subdirectory under the supplied scratch root and removes it in `finally`; cleanup failure also fails the result. The enclosing authorized job remains responsible for removing its own packet directory and scratch root, then reporting its cleanup. Do not retry or use a real profile or actual App state.
