# Fork development

Merge work into `develop`, not `master`. Before promotion, run the **ZinPC check**: the pi-agent-skills runner (`native-check` with `fetch-build`) runs the check from `tools/stand` on the `windows-build` artifact of the exact `develop` commit. The project manager then uses the `alexshpunt-clanker` GitHub App to promote that SHA by fast-forward only: `git push origin <checked-develop-sha>:master`. Never squash, rebase or add a merge commit for promotion; nothing else moves `master`. This push publishes the release offered by App Update. Checking that the SHA is the one tested is procedural: the App's update-rule bypass does not enforce it.

The App and the Core are built only in GitHub CI (the `windows-build` and `linux-build` artifacts); checks use those artifacts through `fetch-build`. Never build the App or the Core on ZinPC.
