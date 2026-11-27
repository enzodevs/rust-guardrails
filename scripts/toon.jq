# TOON encoder helpers (spec v4.4). Load with: jq -L <dir> 'include "toon"; ...'
# Covers what rust-guardrails emits: primitives (§7), inline primitive arrays and
# empty arrays (§9.1), tabular arrays of flat objects (§9.3).

def hex4: [(. / 4096 | floor) % 16, (. / 256 | floor) % 16, (. / 16 | floor) % 16, . % 16]
  | map("0123456789abcdef"[.:(. + 1)]) | join("");

def esc: [explode[] |
  if . == 92 then "\\\\" elif . == 34 then "\\\"" elif . == 10 then "\\n"
  elif . == 13 then "\\r" elif . == 9 then "\\t"
  elif . < 32 then "\\u" + hex4
  else [.] | implode end] | join("");

# §7.2: quote when empty, padded, keyword, numeric-like, structural chars,
# controls, the comma delimiter, or a leading "-" / "#".
def tv:
  if type == "string" then
    if test("^$|^[ \\t]|[ \\t]$|^(true|false|null)$|^[+-]?[0-9]+(\\.[0-9]+)?([eE][+-]?[0-9]+)?$|[:\"\\\\\\[\\]{},]|[\u0001-\u001f]|^[-#]")
    then "\"" + esc + "\"" else . end
  elif type == "null" then "null"
  else tostring end;

# key: value
def kv($k; $v): "\($k): \($v | tv)";

# key[N]: a,b  or  key: []
def inline($k):
  if length == 0 then "\($k): []" else "\($k)[\(length)]: \(map(tv) | join(","))" end;

# key[N]{f1,f2}: + one indented row per object  or  key: []
def table($k; $fields):
  if length == 0 then "\($k): []"
  else "\($k)[\(length)]{\($fields | join(","))}:",
       (.[] as $r | "  " + ([$fields[] as $f | $r[$f] | tv] | join(",")))
  end;
