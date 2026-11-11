import errno, fcntl, json, os, pathlib, pty, re, select, signal, struct, subprocess, sys, tempfile, termios, time
TMUX='/Users/ghot/.local/bin/tmux'
ROOT=pathlib.Path(tempfile.mkdtemp(prefix='ps-on-hunt-',dir='/tmp')).resolve()
CHILD=ROOT/'child.py'
CHILD.write_text(r'''
import json, os, pathlib, select, sys, time, tty
root=pathlib.Path(sys.argv[1]); mode=sys.argv[2]; gated=mode=='gated'
tty.setraw(0)
if gated:
 deadline=time.monotonic()+5
 while not (root/'gate').exists():
  if time.monotonic()>deadline: raise SystemExit('gate timeout')
  time.sleep(.005)
wrapped=lambda x:b'\x1bPtmux;'+x.replace(b'\x1b',b'\x1b\x1b')+b'\x1b\\'
if mode!='no-enter':
 os.write(1,b'\x1b[?1049h\x1b[?6l\x1b[r\x1b[?7h\x1b[2J\x1b[H')
warmups=[]
if mode=='post-enter':
 for attempt in range(3):
  os.write(1,wrapped(b'\x1b[6n'))
  data=b''; deadline=time.monotonic()+.4
  while time.monotonic()<deadline:
   if not select.select([0],[],[],deadline-time.monotonic())[0]:break
   data+=os.read(0,4096)
   if b'R' in data:break
  warmups.append(data.hex())
  if data.endswith(b'R'):break
 else:raise SystemExit('post-enter readiness did not complete')
log=[]
for label in ('FIRST','SECOND'):
 payload=b'\x1b]777;PS_'+label.encode()+b'\x07'
 wrapped=lambda x:b'\x1bPtmux;'+x.replace(b'\x1b',b'\x1b\x1b')+b'\x1b\\'
 sent=time.monotonic()
 os.write(1,wrapped(payload)); os.write(1,wrapped(b'\x1b[6n'))
 data=b''; deadline=time.monotonic()+.8
 while time.monotonic()<deadline:
  if not select.select([0],[],[],deadline-time.monotonic())[0]:break
  data+=os.read(0,4096)
  if b'R' in data:break
 log.append({'label':label,'sent':sent,'reply':data.hex(),'finished':time.monotonic()})
 time.sleep(.05)
(root/'child-result.json').write_text(json.dumps({'operations':log,'warmups':warmups}))
''')

def case(policy, gated, index):
 root=ROOT/f'{policy}-{gated}-{index}';root.mkdir()
 socket=root/'s'; config=root/'tmux.conf';config.write_text(f'set -g allow-passthrough {policy}\nset -g exit-empty on\nset -g status off\n')
 master,slave=pty.openpty();fcntl.ioctl(slave,termios.TIOCSWINSZ,struct.pack('HHHH',24,80,0,0))
 def terminal():os.setsid();fcntl.ioctl(0,termios.TIOCSCTTY,0)
 env=dict(os.environ,TERM='xterm-256color');env.pop('TMUX',None);env.pop('TMUX_PANE',None);env.pop('STY',None)
 process=None; raw=bytearray(); parsed=bytearray(); events=[]; topology=[]; gate=False
 try:
  process=subprocess.Popen([TMUX,'-S',str(socket),'-f',str(config),'new-session','-s','probe',sys.executable,str(CHILD),str(root),gated],stdin=slave,stdout=slave,stderr=slave,env=env,preexec_fn=terminal,close_fds=True)
  os.set_blocking(master,False); deadline=time.monotonic()+8
  while time.monotonic()<deadline:
   if select.select([master],[],[],.01)[0]:
    try:chunk=os.read(master,65536)
    except OSError as error:
     if error.errno==errno.EIO:break
     raise
    if not chunk:break
    raw.extend(chunk);parsed.extend(chunk)
    while match:=re.search(rb'\x1b\]777;PS_(FIRST|SECOND)\x07|\x1b\[6n',parsed):
     data=bytes(match[0]);del parsed[:match.end()]
     events.append({'time':time.monotonic(),'bytes':data.hex()})
     if data==b'\x1b[6n':os.write(master,b'\x1b[1;1R')
   if gated=='gated' and not gate and socket.exists():
    result=subprocess.run([TMUX,'-S',str(socket),'list-panes','-t','probe','-F','#{pane_active}|#{window_active}|#{session_attached}|#{window_visible}'],capture_output=True,text=True,timeout=1)
    clients=subprocess.run([TMUX,'-S',str(socket),'list-clients','-F','#{client_tty}|#{client_flags}|#{client_session}'],capture_output=True,text=True,timeout=1)
    topology.append({'time':time.monotonic(),'panes':result.stdout.strip(),'clients':clients.stdout.strip()})
    if result.stdout.startswith('1|1|1|') and clients.stdout.strip():
     (root/'gate').touch();gate=True
   if process.poll() is not None:
    # Drain all final bytes in the next iteration, then stop once child report exists.
    if (root/'child-result.json').exists():break
  if process.poll() is None:
   try:process.wait(timeout=1)
   except subprocess.TimeoutExpired:raise RuntimeError('private case deadline')
  value={'policy':policy,'gated':gated,'rc':process.returncode,'events':events,'topology':topology,'child':json.loads((root/'child-result.json').read_text())}
  (root/'outer.bin').write_bytes(raw);(root/'case.json').write_text(json.dumps(value,indent=2))
  return value
 finally:
  if socket.exists():subprocess.run([TMUX,'-S',str(socket),'kill-server'],stdout=subprocess.DEVNULL,stderr=subprocess.DEVNULL,timeout=2)
  if process is not None and process.poll() is None:
   process.terminate()
   try:process.wait(timeout=2)
   except subprocess.TimeoutExpired:process.kill();process.wait(timeout=2)
  os.close(master);os.close(slave)

results=[]
for policy in ('on','all'):
 for gated in ('immediate','gated','post-enter','no-enter'):
  for i in range(3):
   value=case(policy,gated,i);results.append(value)
   print(policy,gated,i,'outer',[bytes.fromhex(e['bytes']).decode('ascii') for e in value['events']],'child replies',[e['reply'] for e in value['child']['operations']], 'warmups',value['child']['warmups'],flush=True)
(ROOT/'results.json').write_text(json.dumps(results,indent=2))
print('ARTIFACTS',ROOT)
