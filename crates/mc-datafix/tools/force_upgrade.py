# Copy a generated world and upgrade it with the official 26.3 server (--forceUpgrade). Forced-chunk
# data is removed from the copy first, so the started server loads no chunk at all (no players, no
# persistent chunks); after "Done" it is stopped gracefully. (Vanilla may still leave the last chunk of a
# storage un-rewritten: RegionStorageUpgrader closes its IOWorker without joining the final write.)
#   python3 -I force_upgrade.py <src-world-dir> <workdir> <server.jar> <port>
import os, re, shutil, signal, subprocess, sys, threading, time
src, work, jar, port = sys.argv[1], sys.argv[2], sys.argv[3], sys.argv[4]
if os.path.exists(work):
    shutil.rmtree(work)
os.makedirs(work)
shutil.copytree(src, os.path.join(work, 'world'), ignore=shutil.ignore_patterns('session.lock'))
for root, dirs, files in os.walk(os.path.join(work, 'world')):
    for f in files:
        if f in ('chunks.dat', 'tickets.dat', 'chunk_tickets.dat', 'chunks.dat_old', 'tickets.dat_old', 'chunk_tickets.dat_old'):
            os.remove(os.path.join(root, f))
open(os.path.join(work, 'eula.txt'), 'w').write('eula=true\n')
open(os.path.join(work, 'server.properties'), 'w').write('server-port=%s\nonline-mode=false\nlevel-name=world\nmanagement-server-enabled=false\n' % port)
p = subprocess.Popen(stdin=subprocess.PIPE, args=['/usr/bin/java', '-Xmx2G', '-XX:ActiveProcessorCount=4', '-jar', jar, '--forceUpgrade', '--nogui'],
                     cwd=work, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True, bufsize=1)
log = open(os.path.join(work, 'upgrade.log'), 'w')
finished = False
stopped = False
loaded_none = False
start = time.time()
for line in p.stdout:
    log.write(line); log.flush()
    if 'World optimization finished' in line:
        finished = True
    if 'Loading 0 persistent chunks' in line:
        loaded_none = True
    if finished and 'Done (' in line and not stopped:
        p.stdin.write('stop\n'); p.stdin.flush()
        stopped = True
    if time.time() - start > 1200:
        p.kill(); break
p.wait()
log.close()
print('upgraded' if finished and stopped and loaded_none else 'FAILED', work)
