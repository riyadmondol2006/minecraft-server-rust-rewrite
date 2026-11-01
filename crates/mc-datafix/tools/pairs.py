# Extract ("a", "b") string pairs from a region of a Java file: pairs.py <file> <start-regex> <end-regex> <rust-name>
import re, sys
src = open(sys.argv[1]).read()
m = re.search(sys.argv[2], src)
start = m.start()
end = src.index(sys.argv[3], m.end())
region = src[start:end]
pairs = re.findall(r'(?:put|of)\(\s*"([^"]*)",\s*"([^"]*)"\)', region)
if not pairs:
    flat = re.findall(r'"([^"]*)"', region)
    pairs = list(zip(flat[0::2], flat[1::2]))
print('pub const %s: &[(&str, &str)] = &[' % sys.argv[4])
for a, b in pairs:
    print('    ("%s", "%s"),' % (a, b))
print('];')
