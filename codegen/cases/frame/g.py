import gdb
gdb.execute('set pagination off'); gdb.execute('set debuginfod enabled off')
gdb.execute('starti',to_string=True)
for name in ('deep','wide'):
    s=gdb.lookup_static_symbol('p::'+name) or gdb.lookup_global_symbol('p::'+name)
    gdb.Breakpoint('*'+hex(int(s.symtab.objfile and gdb.block_for_pc(int(s.value().address)).start)))
gdb.execute('continue',to_string=True); bad=total=probed=0
for _ in range(2):
    f=gdb.newest_frame().name(); regs=set()
    for k in range(200):
        fr=gdb.newest_frame()
        if fr.name()!=f: break
        total+=1; o=fr.older()
        if o is None or not (o.name() or '').endswith('main'):
            bad+=1; print('BAD',f,hex(fr.pc()),o and o.name())
        if 'sub' in gdb.execute('x/i $pc',to_string=True) and '0x1000' in gdb.execute('x/i $pc',to_string=True): probed+=1
        gdb.execute('stepi',to_string=True)
    gdb.execute('continue',to_string=True)
print('steps',total,'bad',bad,'probe steps',probed)
print('GOOD' if total and probed and not bad else 'WRONG')
