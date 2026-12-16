#include <windows.h>
#include <cstdio>
#include <cstdint>
#include <cstring>
#define G(r,name,...) ((r(*)(__VA_ARGS__))GetProcAddress(h,#name))
static HANDLE f,rd; static int bt; static const int N=64;
static void show(const char*w){Sleep(60);BYTE b[78];DWORD g;int len=bt?78:64,c=bt?3:1;printf("%s:\n",w);
 while(ReadFile(rd,b,len,&g,0)&&g==(DWORD)len){printf("   id %02x flags %02x %02x motors %d %d L2",b[0],b[c],b[c+1],b[c+2],b[c+3]);for(int i=0;i<7;i++)printf(" %02x",b[c+21+i]);printf("  R2");for(int i=0;i<7;i++)printf(" %02x",b[c+10+i]);puts("");}}
static void layer(int flags,const char*l2,const char*r2,int m=0){BYTE b[78]={0};int c=bt?3:1;b[0]=bt?0x31:2;b[c]=flags;b[c+2]=b[c+3]=m;memcpy(b+c+21,l2,7);memcpy(b+c+10,r2,7);BYTE was[78];memcpy(was,b,78);DWORD g=0;
 BOOL w=WriteFile(f,b,bt?78:64,&g,0);if(!w||memcmp(was,b,78)||g!=(bt?78u:64u))puts("LAYER'S WRITE IS NOT AS IT WAS");}
int main(int a,char**v){bt=a>1&&v[1][0]=='b';bool term=a>2;setvbuf(stdout,0,_IONBF,0);HMODULE h=LoadLibraryA("ViceHook.dll");G(void,title)();
 f=CreateFileA("pad.bin",FILE_APPEND_DATA,3,0,CREATE_ALWAYS,0,0);rd=CreateFileA("pad.bin",GENERIC_READ,3,0,OPEN_EXISTING,0,0);
 CopyFileA("EnhancedTriggers.asi","c1.dll",0);CopyFileA("EnhancedTriggers.asi","c2.dll",0);HMODULE p=LoadLibraryA("c1.dll");printf("plugin %d\n",!!p);
 G(void,begin)();auto tick=G(void,tick);auto eff=G(int,effect,int,int,const BYTE*);auto veh=G(int,vehicle,int);auto weap=G(int,weapon,DWORD,DWORD);tick();
 const char*Z="\0\0\0\0\0\0\0",*F="\5\0\0\0\0\0\0";
 const BYTE brake[10]={0,0,0,0,0,0,0,2,1,1},notch[10]={0,0,0,0,0,0,0,1,0,0},aim[10]={1,1,1,1,1,1,1,2,2,1},gun[10]={2,6,3};
 layer(3,Z,Z,7);show("first report: nothing to change");
 printf("title's own answers: vehicle %d weapon %d apply %d\n",veh(1),weap(0x362c337e,0x18d5fa97),eff(2,7,brake));eff(3,7,notch);
 layer(0xF,"\x21\x80\x03\0\0\x20\0","\x21\x80\0\0\0\0\0");show("car, with the layer's report");
 eff(2,2,0);eff(3,2,0);layer(0xF,F,F);veh(1);show("car, the title lets go (pedals stay)");
 veh(0);show("out of the car (sent by the mod)");
 eff(2,7,aim);eff(3,4,gun);layer(0xF,"\x21\xff\3\0\0\x20\1","\x25\x44\0\2\0\0\0");show("pistol");
 weap(0x5694b416,0x39d5c192);show("rifle, no news from the title");
 layer(3,Z,Z);show("layer reports motors only");
 layer(0xF,F,F);show("layer lets go on its own: muted");
 eff(3,4,(const BYTE*)"\2\7\3");show("title asks again");
 eff(3,2,0);show("R2 let go while aiming, at once");Sleep(120);show("a moment later: empty click");eff(3,4,gun);show("loaded");
 eff(2,2,0);eff(3,2,0);show("title lets go, layer's triggers are off");
 eff(2,7,aim);eff(3,4,gun);auto ammo=G(void,ammo,int,int);auto cls=G(void,cls,int);auto many=[&]{for(int i=0;i<4;i++)tick();};
 many();show("rifle with rounds");ammo(0,1);many();show("the last magazine: it still fires, so the rifle's own pull");ammo(5,0);many();show("found rounds");
 eff(2,2,0);eff(3,2,0);show("holstered");const BYTE ones[10]={1,1,1,1,1,1,1,1,1,1};
 veh(1);eff(3,7,ones);eff(2,7,ones);show("car starts");eff(2,2,0);eff(3,2,0);eff(2,7,brake);veh(1);show("car drives");eff(2,2,0);veh(0);show("left");
 auto ride=G(void,ride,uint64_t,float,float);const uint64_t MOTO=0x036FE6FD0A3959A0ull,BMX=0x70D54E4D43616BCBull,VAN=0x3B0670BEA7102573ull;
 ride(MOTO,0,0);cls(0);veh(1);tick();show("motorcycle mounted");eff(3,7,ones);eff(2,7,ones);show("it starts");eff(2,2,0);eff(3,2,0);Sleep(110);veh(1);show("it rides");
 ride(MOTO,12,11.9f);eff(2,7,brake);eff(3,7,notch);veh(1);tick();show("it brakes");ride(MOTO,1,-1);tick();show("pushed back: L2 free");ride(MOTO,4,4);tick();show("forward again");
 eff(2,2,0);eff(3,2,0);veh(0);tick();show("left");
 ride(BMX,3,3);veh(1);tick();eff(2,7,brake);eff(3,7,notch);show("bicycle: a light brake only");eff(2,2,0);eff(3,2,0);veh(0);tick();
 ride(VAN,3,3);cls(7);veh(1);tick();show("a car of class 7: nothing new");veh(0);tick();cls(0); {const BYTE hw[10]={0,3,50};ride(VAN,0,0);veh(1);tick();eff(3,5,hw);show("minigame: the title's buzz only");eff(3,2,0);veh(0);tick();show("left");}
 weap(0xc24e18bf,0x5c4c5883);show("grenade");weap(0,0);show("empty hands");
 FreeLibrary(p);HMODULE q=LoadLibraryA("c2.dll");printf("reload %d first %d\n",!!q,!!GetModuleHandleA("c1.dll"));G(void,begin)();tick();
 auto press=G(void,press,DWORD);press(0x72);press(0x25);veh(1);show("menu: unchanged, then a car");press(0x27);veh(1);show("menu: enhanced again");
 HANDLE o=CreateFileA("other.bin",GENERIC_WRITE,0,0,CREATE_ALWAYS,0,0);BYTE x[40]={9};DWORD g;WriteFile(o,x,40,&g,0);CloseHandle(o);
 printf("layer saw %d effects\n",G(int,layers)());fflush(stdout);veh(1);Sleep(30);if(term)TerminateProcess(GetCurrentProcess(),0);ExitProcess(0);}
