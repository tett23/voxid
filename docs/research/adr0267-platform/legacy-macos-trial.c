#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <errno.h>
#include <fcntl.h>
#include <unistd.h>
#include <pthread.h>
#include <sys/mman.h>
#include <sys/resource.h>
#include <mach/mach.h>
#include <mach/mach_time.h>
#include <mach/thread_policy.h>
static double tb; static int secs;
struct r{int rt; int kr; double max; long n,o10,o100,o1000;};
static void*run(void*a){struct r*r=a;
 if(r->rt){uint32_t p=5e6/tb; struct thread_time_constraint_policy c={p,p/2,p*85/100,1};
  r->kr=thread_policy_set(mach_thread_self(),THREAD_TIME_CONSTRAINT_POLICY,(thread_policy_t)&c,THREAD_TIME_CONSTRAINT_POLICY_COUNT);}
 uint64_t s=mach_absolute_time(),l=s;
 while((mach_absolute_time()-s)*tb<secs*1e9){mach_wait_until(l+(uint64_t)(5e6/tb));uint64_t n=mach_absolute_time();double g=(n-l)*tb/1e6;l=n;r->n++;if(g>r->max)r->max=g;r->o10+=g>10;r->o100+=g>100;r->o1000+=g>1000;}
 return 0;}
int main(int c,char**v){secs=atoi(v[1]);mach_timebase_info_data_t i;mach_timebase_info(&i);tb=(double)i.numer/i.denom;
 struct rlimit rl;getrlimit(RLIMIT_MEMLOCK,&rl);printf("uid=%d memlock=%llu\n",getuid(),(unsigned long long)rl.rlim_cur);
 char n[32];snprintf(n,32,"/vx0262-trial-%d",getpid());size_t L=(32ul*2*96000*8+16383)/16384*16384,H=512ul<<20;
 int f=shm_open(n,O_CREAT|O_EXCL|O_RDWR,0600);if(f<0){perror("shm_open");return 1;}shm_unlink(n);
 if(ftruncate(f,L)){perror("ftruncate");return 1;}void*m=mmap(0,L,PROT_READ|PROT_WRITE,MAP_SHARED,f,0);if(m==MAP_FAILED){perror("mmap");return 1;}
 int e=mlock(m,L);printf("shm bytes=%zu mlock=%s\n",L,e?strerror(errno):"ok");
 void*h=mmap(0,H,PROT_READ|PROT_WRITE,MAP_ANON|MAP_PRIVATE,-1,0);e=mlock(h,H);printf("clips bytes=%zu mlock=%s (both held)\n",H,e?strerror(errno):"ok");munmap(h,H);
 struct r a={1},b={0};pthread_t x,y;double l0[3],l1[3];getloadavg(l0,3);pthread_create(&x,0,run,&a);pthread_create(&y,0,run,&b);pthread_join(x,0);pthread_join(y,0);getloadavg(l1,3);
 printf("load start %.0f end %.0f\n",l0[0],l1[0]);
 printf("rt kr=%d n=%ld max_gap_ms=%.1f >10ms=%ld >100ms=%ld >1s=%ld\n",a.kr,a.n,a.max,a.o10,a.o100,a.o1000);
 printf("normal n=%ld max_gap_ms=%.1f >10ms=%ld >100ms=%ld >1s=%ld\n",b.n,b.max,b.o10,b.o100,b.o1000);}
