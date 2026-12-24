bash -c install -d -m 0755 /run/overdrive /run/overdrive/vm && stat -c "%a %U:%G %n" /run/overdrive /run/overdrive/vm; echo "umask=$(umask)"
