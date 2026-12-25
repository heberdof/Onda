# licencas.py FOLDER [OPTIONS OF CARGO]: puts in FOLDER the licence of every crate built into Onda, one folder each,
# and, for the ones under the MPL, where their source is. Run in the root of Onda, after the build, by what makes
# the packages.
import glob, os, shutil, subprocess, sys, tomllib
out, options = sys.argv[1], sys.argv[2:]
tree = subprocess.run(["cargo", "tree", "-p", "koema-onda", "-e", "normal", "--prefix", "none", "--locked", *options],
                      check=True, capture_output=True, text=True).stdout.splitlines()
built = {tuple(line.split()[:2]) for line in tree if line.strip() and "(/" not in line}
home = os.environ.get("CARGO_HOME", os.path.expanduser("~/.cargo"))
missing = []
for name, version in sorted(built):
    folders = glob.glob(os.path.join(home, "registry", "src", "*", name + "-" + version[1:]))
    if not folders:
        sys.exit("no source folder for the crate " + name + " " + version)
    folder = folders[0]
    with open(os.path.join(folder, "Cargo.toml"), "rb") as f:
        package = tomllib.load(f)["package"]
    expression = package.get("license", "")
    texts = [f for pattern in ("LICENSE*", "LICENCE*", "COPYING*", "NOTICE*", "UNLICENSE*", "license*")
             for f in glob.glob(os.path.join(folder, pattern)) if os.path.isfile(f)]
    target = os.path.join(out, name + "-" + version[1:])
    os.makedirs(target, exist_ok=True)
    with open(os.path.join(target, "LICENSE-EXPRESSION"), "w") as f:
        f.write(str(expression) + "\n")
    for text in texts:
        shutil.copy(text, target)
    # the MPL asks that who receives the program be told where the source of its files is
    if "MPL" in str(expression):
        with open(os.path.join(target, "SOURCE"), "w") as f:
            f.write(f"{name} {version[1:]} is built into Onda unchanged, under the licence {expression}. Its source: "
                    f"https://crates.io/crates/{name}/{version[1:]} and, of who makes it, {package['repository']}\n")
        if not texts:
            sys.exit("no licence text in the crate " + name + " " + version)
    if not texts:
        missing.append(name + " " + version + " (" + str(expression) + ")")
print(len(built), "crates; with no licence text of their own (the expression is kept; the texts of the common ones come with Rust):")
for line in missing:
    print("  " + line)
