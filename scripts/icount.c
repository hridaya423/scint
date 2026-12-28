// icount CMD.. : user instructions of the command and its children on stderr
#define _GNU_SOURCE
#include <linux/perf_event.h>
#include <sys/syscall.h>
#include <sys/wait.h>
#include <unistd.h>
#include <string.h>
#include <stdio.h>
int main(int c,char**v){struct perf_event_attr a;memset(&a,0,sizeof a);a.size=sizeof a;a.config=1;a.exclude_kernel=1;a.exclude_hv=1;a.inherit=1;a.disabled=1;a.enable_on_exec=1;
int p[2];pipe(p);pid_t k=fork();if(!k){char x;close(p[1]);read(p[0],&x,1);execvp(v[1],v+1);_exit(127);}
int f=syscall(SYS_perf_event_open,&a,k,-1,-1,0);close(p[0]);write(p[1],"x",1);int s;waitpid(k,&s,0);long long n=-1;read(f,&n,8);fprintf(stderr,"%lld\n",n);return WEXITSTATUS(s);}
