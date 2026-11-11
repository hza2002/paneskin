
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
