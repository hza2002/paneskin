import fcntl, os, tempfile
with tempfile.TemporaryDirectory(prefix='ps-lock-description-') as root:
    path = root + '/catalog.lock'
    locked = open(path, 'w+b')
    fcntl.flock(locked, fcntl.LOCK_EX | fcntl.LOCK_NB)
    inherited = os.dup(locked.fileno())
    contender = open(path, 'rb')
    locked.close()
    try:
        fcntl.flock(contender, fcntl.LOCK_SH | fcntl.LOCK_NB)
    except BlockingIOError:
        print('parent close with inherited duplicate: BUSY')
    else:
        raise AssertionError('hypothesis disproved: close alone released shared-description lock')
    fcntl.flock(inherited, fcntl.LOCK_UN)
    fcntl.flock(contender, fcntl.LOCK_SH | fcntl.LOCK_NB)
    print('explicit unlock while duplicate remains open: AVAILABLE')
    os.close(inherited)
