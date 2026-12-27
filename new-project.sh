#!/usr/bin/env bash
# Makes a new project for the HP 48 from `template`, in any directory:
#
#     ./new-project.sh ../square
set -euo pipefail

fail() {
    echo "error: $1" >&2
    exit 1
}

[ $# = 1 ] || fail "usage: new-project.sh DIRECTORY"
root=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
project=$1
name=$(basename "$project")
[[ $name =~ ^[a-z][a-z0-9_-]*$ ]] ||
    fail "\`$name\` is not a good name: use small letters, digits, - and _"
[ ! -e "$project" ] || fail "$project exists already"

echo "Building Ferrosat..."
(cd "$root" && cargo build --workspace)
[ -e "$root/target/debug/librustc_codegen_saturn.so" ] ||
    fail "the compiler is not where it should be. Only Linux is supported so far."

mkdir -p "$project/src" "$project/.cargo"
for file in Cargo.toml .cargo/config.toml .gitignore src/main.rs; do
    sed "s/{{name}}/$name/" "$root/template/$file" >"$project/$file"
done
ln -s "$root" "$project/ferrosat"
cp "$root/rust-toolchain.toml" "$project/"

cat <<END

Made $project. To try it in the simulator, with 12 on the stack:

    cd $project
    cargo run -- --push 12
END
