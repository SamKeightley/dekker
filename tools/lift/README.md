# Dekker C-to-Dekker Migration Assistant (`dekker lift`, F21 / P7.4b, `#68`)

Zero-dependency Python 3 migration assistant lifting legacy C AoS `typedef struct` and `typedef enum` declarations into canonical Edition 2027 SoA `[Static] region` modules while flagging `malloc`/`free`, raw pointers, `NULL` checks, and `#define` macros with explicit `// REVIEW:` annotations.

## Quickstart
```sh
python3 tools/lift/dekker_lift.py legacy.h --namespace Migrated.Core --capacity 1024 -o src/core.dk --json
python3 -m unittest discover -s tools/lift -p 'test_*.py' -v
```
