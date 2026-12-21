// A stand-in ViceHook.dll with a small stand-in title.
#include <windows.h>
#include <cstdio>
#include <cstdint>
#include <cstring>
#define X extern "C" __declspec(dllexport)
typedef void (*KH)(DWORD,WORD,BYTE,BOOL,BOOL,BOOL,BOOL);
static KH kh; static void(*mainf)(); static void*host,*fib; static BYTE*t; static DWORD group; static uint64_t holder[300],weap[8],def[8],player[32]; static int seen; static uint64_t veh[40];
typedef BYTE(*A)(void*,const void*);
static BYTE layer(void*a,const void*b){seen++;return ((A)(t+0xC16250))(a,b);}
static void(*unl)(); X void unloadHandlerRegister(HMODULE,void(*u)()){unl=u;} X int unload(){if(!unl)return 0;auto u=unl;unl=0;u();mainf=0;kh=0;return 1;}
X void scriptRegister(HMODULE,void(*m)()){mainf=m;} X void scriptUnregister(HMODULE){} X void scriptWait(DWORD){SwitchToFiber(host);}
X void keyboardHandlerRegister(KH h){kh=h;} X void keyboardHandlerUnregister(KH){kh=0;} X void blockGameInput(uint32_t){}
X void drawRect(float,float,float,float,uint32_t){} X void drawText(const char*,float,float,float,uint32_t,int){}
X void showNotification(const char*s){printf("notify: %s\n",s);} X void logLine(const char*s){printf("log: %s\n",s);}
X BOOL getPadState(void*p){memset(p,0,12);return 0;}
X uint32_t getHookVersion(){return 0x303;} X uint32_t getGameVersion(){return 1794606036;} X void*getGameBase(){return t;}
static void CALLBACK fm(void*){mainf();}
X void title(){SIZE_T z=0x0B070000;t=(BYTE*)VirtualAlloc(0,z,MEM_RESERVE|MEM_COMMIT,PAGE_EXECUTE_READWRITE);
 memcpy(t,"MZ",2);*(DWORD*)(t+0x3C)=0x80;*(DWORD*)(t+0x80)=0x4550;*(DWORD*)(t+0xD0)=(DWORD)z;
 memcpy(t+0xC16250,"\xB0\x07\xC3",3);
 for(int k=0;k<10;k++){BYTE*f=t+0x2000+k*16;memcpy(f,"\xB8\0\0\0\0\xC3",6);f[1]=k;((void**)(t+0x3000+k*16))[0]=((void**)(t+0x3000+k*16))[1]=f;}
 auto call=[](DWORD at,DWORD to){memcpy(t+at-4,"\x48\x83\xEC\x28",4);t[at]=0xE8;*(int*)(t+at+1)=(int)(to-at-5);memcpy(t+at+5,"\x48\x83\xC4\x28\xC3",5);};
 call(0xD1AB6A,0xD1B510);call(0xD1ACE2,0xD1B090);memcpy(t+0xD1B510,"\xB0\x09\xC3",3);memcpy(t+0xD1B090,"\xB8\x2A\0\0\0\xC3",6);
 auto ret=[](DWORD at,void*p,bool deref){BYTE*f=t+at;*f++=0x48;*f++=0xB8;memcpy(f,&p,8);f+=8;if(deref){*f++=0x8B;*f++=0;}*f=0xC3;};
 ret(0x4DD7540,holder,false);ret(0x213C320,&group,true);weap[5]=(uint64_t)def;*(void**)(t+0x65F1CF0)=(void*)layer;}
X int vehicle(int in){((BYTE*)holder)[16]=in?0x20:0;holder[275]=in?(uint64_t)veh:0;return ((BYTE(*)(void*,void*))(t+0xD1AB66))(player,player);}
X int weapon(DWORD hash,DWORD g){group=g;*(DWORD*)((BYTE*)def+0x20)=hash;DWORD o;return ((DWORD(*)(void*,void*))(t+0xD1ACDE))(&o,hash?weap:0);}
X int effect(int target,int kind,const BYTE*v){struct{void*v;DWORD t,p;BYTE d[16];}o={t+0x3000+kind*16,(DWORD)target,0,{0}};if(v)memcpy(o.d,v,10);void*l[1]={&o};struct{void*p;DWORD n;}li={l,1};
 return (*(A*)(t+0x65F1CF0))(0,&li);}
static uint64_t nid,args[8],ret[4]; static int na,rounds=12,shoot,bike; static uint64_t model=0x3B0670BEA7102573ull; static float sp,fw;
X void nativeInit(uint64_t i){nid=i;na=0;} X void nativePush64(uint64_t c){args[na++]=c;} X BOOL nativeExists(uint64_t){return 1;}
X uint64_t*nativeCall(){memset(ret,0,sizeof ret); bool me=args[0]==0x1111&&args[1]==0x2222,car=args[0]==0x3333&&args[1]==0x4444;
 if(car&&nid!=0x6471F11FF69D8A77ull){if(nid==0x6DEF2C9A2589560Cull)ret[0]=model;else if(nid==0x5ACC207E04945AEFull)memcpy(ret,&sp,4);else if(nid==0x95BE623A0D24F67Eull&&args[2]==1)memcpy((char*)ret+4,&fw,4);return ret;}
 if(nid==0x6471F11FF69D8A77ull){ret[0]=0x1111;ret[1]=0x2222;}else if(!me)printf("NATIVE WITHOUT THE PED\n");
 else if(nid==0xCD94608B80152C74ull)ret[0]=0xA330;else if(nid==0xAA86B93EC62DDFCEull)ret[0]=args[2]==0xA330?rounds:99;else if(nid==0x32F80E5ECB9E97D7ull)ret[0]=shoot;else if(nid==0xE5D157829F6B52FEull){if(holder[275]){ret[0]=0x3333;ret[1]=0x4444;}}else if(nid==0x94C74948338D2A83ull)ret[0]=bike;return ret;}
X void ammo(int n,int s){rounds=n;shoot=s;} X void onbike(int b){bike=b;} X void ride(uint64_t m,float s,float f){model=m;sp=s;fw=f;} X void cls(int c){((BYTE*)veh)[250]=c;}
X void begin(){host=IsThreadAFiber()?GetCurrentFiber():ConvertThreadToFiber(0);fib=CreateFiber(1<<20,fm,0);}
X void tick(){SwitchToFiber(fib);} X int layers(){return seen;}
X void press(DWORD k){kh(k,1,0,0,0,0,0);kh(k,1,0,0,0,1,1);SwitchToFiber(fib);}
