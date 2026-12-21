# Generates exact reference vectors for the 80-bit soft-float (exact rational arithmetic).
import random
from fractions import Fraction as F
from decimal import Decimal, getcontext
random.seed(5886)
BIAS=16383
def enc(sign,exp,man): return "%d:%04X:%016X"%(sign,exp,man)
def rand_f80(emin=-200,emax=200):
    e=random.randint(emin,emax); man=random.getrandbits(63)|(1<<63)
    if random.random()<0.1: man=(1<<63)|(random.getrandbits(8)<<55)
    return (random.random()<0.5, e+BIAS, man)
def val(x):
    s,e,m=x; v=F(m,1)*F(2)**(e-BIAS-63); return -v if s else v
def rnd(q,rc,p):
    if q==0: return None
    s=q<0; a=abs(q)
    e=a.numerator.bit_length()-a.denominator.bit_length()
    while F(2)**e>a: e-=1
    while F(2)**(e+1)<=a: e+=1
    sc=a*F(2)**(p-1-e); ip=sc.numerator//sc.denominator; fr=sc-ip
    if fr!=0:
        if rc==0:
            if fr>F(1,2) or (fr==F(1,2) and ip&1): ip+=1
        elif rc==1:
            if s: ip+=1
        elif rc==2:
            if not s: ip+=1
    if ip==1<<p: ip>>=1; e+=1
    return (s,e+BIAS,ip<<(64-p)), fr!=0
def isqrt(n):
    x=1<<((n.bit_length()+1)//2)
    while True:
        y=(x+n//x)//2
        if y>=x: break
        x=y
    while x*x>n: x-=1
    while (x+1)*(x+1)<=n: x+=1
    return x
out=[]
for i in range(6000):
    op=random.choice(["add","sub","mul","div","sqrt"])
    rc=random.randint(0,3); p=random.choice([24,53,64,64])
    a=rand_f80(); b=rand_f80()
    if op in("add","sub") and random.random()<0.5:
        b=(b[0],a[1]+random.randint(-3,3),b[2])
    if op=="sqrt":
        a=(False,a[1],a[2]); va=val(a)
        # exact sqrt rounding: work with integer sqrt at high precision
        e=0
        # q = sqrt(va): compute floor(sqrt(va*2^(2k))) for large k
        k=200
        num=va*F(2)**(2*k); n=num.numerator//num.denominator
        r=isqrt(n); exact = (r*r==n and num.denominator==1)
        # represent as fraction r/2^k (+tiny if inexact)
        q=F(r,1)/F(2)**k
        if not exact: q+=F(1,2**(k+60))
        res,inex=rnd(q,rc,p)
        out.append("%s %d %d %s - %s"%(op,rc,p,enc(*a),enc(*res)))
        continue
    va=val(a); vb=val(b)
    q={"add":va+vb,"sub":va-vb,"mul":va*vb,"div":va/vb}[op]
    if q==0: continue
    res,inex=rnd(q,rc,p)
    out.append("%s %d %d %s %s %s"%(op,rc,p,enc(*a),enc(*b),enc(*res)))
# FDIV test value
a=F(4195835); b=F(3145727)
res,_=rnd(a/b,0,64)
ea=4195835 .bit_length()-1; eb=3145727 .bit_length()-1
out.append("div 0 64 %s %s %s"%(enc(False,BIAS+ea,4195835<<(63-ea)),enc(False,BIAS+eb,3145727<<(63-eb)),enc(*res)))
open("tests/data/f80_vectors.txt","w").write("\n".join(out)+"\n")
print(len(out))
