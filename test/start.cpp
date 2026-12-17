// The layer reads the pad and writes nothing: are the triggers set all the same?
#include <windows.h>
#include <cstdio>
#include <cstdint>
#include <cstring>
#define G(r,name,...) ((r(*)(__VA_ARGS__))GetProcAddress(h,#name))
int main(int a,char**v){bool bt=a>1&&v[1][0]=='b';DWORD n=bt?78:64,g;setvbuf(stdout,0,_IONBF,0);HMODULE h=LoadLibraryA("ViceHook.dll");G(void,title)();
 BYTE in[78]={0};in[0]=bt?0x31:1;in[bt?9:8]=8;HANDLE w=CreateFileA("pad.bin",GENERIC_WRITE,3,0,CREATE_ALWAYS,0,0);WriteFile(w,in,n,&g,0);CloseHandle(w);
 HANDLE f=CreateFileA("pad.bin",GENERIC_READ|FILE_APPEND_DATA,3,0,OPEN_EXISTING,0,0);
 CopyFileA("EnhancedTriggers.asi","c1.dll",0);LoadLibraryA("c1.dll");G(void,begin)();auto tick=G(void,tick);tick();
 auto eff=G(int,effect,int,int,const BYTE*);auto veh=G(int,vehicle,int);const BYTE brake[10]={0,0,0,0,0,0,0,2,1,1};
 auto size=[&]{Sleep(80);return (int)GetFileSize(f,0);};
 veh(1);eff(2,7,brake);tick();printf("before any read: %d bytes sent\n",size()-(int)n);
 BYTE b[547];OVERLAPPED o={};ReadFile(f,b,sizeof b>n?n:sizeof b,&g,&o);GetOverlappedResult(f,&o,&g,1);printf("read %d\n",(int)g);
 int s=size()-(int)n;printf("after a read: %d bytes sent\n",s);
 if(s>0){BYTE r[547]={0};OVERLAPPED p={};p.Offset=n;HANDLE q=CreateFileA("pad.bin",GENERIC_READ,3,0,OPEN_EXISTING,0,0);ReadFile(q,r,s>547?547:s,&g,&p);int c=bt?3:1;
  printf("id %02x flags %02x %02x motors %d %d L2",r[0],r[c],r[c+1],r[c+2],r[c+3]);for(int i=0;i<7;i++)printf(" %02x",r[c+21+i]);puts("");}
 TerminateProcess(GetCurrentProcess(),0);}
