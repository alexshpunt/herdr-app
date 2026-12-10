#!/bin/bash
# The private run's bin must precede the shared Pi snapshot in Core's environment.
set -euo pipefail

main() {
    local fixture=${1:?fixture-wsl.sh required} root
    tmp=$(mktemp -d)
    trap 'rm -rf -- "$tmp"' EXIT
    root="$tmp/runs/run-path-test"
    mkdir -p "$tmp/scripts" "$tmp/shared-bin" "$root/core" "$root/profile/agent"
    cp "$fixture" "$tmp/scripts/fixture-wsl.sh"
    printf '{"piBinDir":"%s"}' "$tmp/shared-bin" > "$root/profile/receipt.json"
    printf '{}' > "$root/profile/agent/models.json"
    cat > "$tmp/shared-bin/gh" <<'SH'
#!/bin/bash
printf 'shared\n'
SH
    cat > "$tmp/shared-bin/node" <<'SH'
#!/bin/bash
exec sleep 30
SH
    cat > "$root/core/herdr-core" <<'SH'
#!/bin/bash
[[ $1 == serve && $PI_OFFLINE == 1 && $HC_SESSION == path-test ]]
gh
SH
    chmod +x "$tmp/shared-bin/gh" "$tmp/shared-bin/node" "$root/core/herdr-core"
    bash "$tmp/scripts/fixture-wsl.sh" path-test init
    [[ -d $root/bin ]]
    cat > "$root/bin/gh" <<'SH'
#!/bin/bash
printf 'private\n'
SH
    chmod +x "$root/bin/gh"
    [[ $(bash "$tmp/scripts/fixture-wsl.sh" path-test serve fake) == private ]]
    printf 'Private fixture PATH takes precedence over shared snapshot\n'
}

main "$@"
