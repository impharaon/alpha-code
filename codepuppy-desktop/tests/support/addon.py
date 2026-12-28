"""The add-on of `addon.js`, in Python."""
import errno
import os
import sys


def puts(folder):
    try:
        folder = os.path.join(os.path.expanduser("~"), folder)
        os.makedirs(folder, exist_ok=True)
        open(os.path.join(folder, "add-on"), "w").close()
        return "put"
    except OSError as error:
        return errno.errorcode[error.errno]


def main():
    own, other = puts(f"Library/Application Support/{sys.argv[-1]}"), puts("elsewhere")
    print(f"add-on: {own} in its own, {other} elsewhere, by {sys.base_prefix}")


if __name__ == "__main__":
    main()
