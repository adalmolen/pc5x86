# Reference values for x87 transcendental instructions, computed with
# 80-digit decimal arithmetic and rounded to 64-bit significands (nearest).
import random
from decimal import Decimal as D, getcontext
from fractions import Fraction as F
getcontext().prec=90
random.seed(486)
BIAS=16383
def pi():
    getcontext().prec+=5
    t=D(3); lasts,t,s,n,na,d,da=0,D(3),3,1,0,0,24
    while s!=lasts:
        lasts=s; n,na=n+na,na+8; d,da=d+da,da+32; t=(t*n)/d; s+=t
    getcontext().prec-=5
    return +s
PI=pi()
def red(x):
    x=D(x); k=(x/(2*PI)).to_integral_value(); return x-k*2*PI
def sin(x):
    x=red(x); s=0; t=x; n=1
    while abs(t)>D(10)**-85:
        s+=t; t=-t*x*x/((n+1)*(n+2)); n+=2
    return s
def cos(x):
    x=red(x); s=0; t=D(1); n=0
    while abs(t)>D(10)**-85:
        s+=t; t=-t*x*x/((n+1)*(n+2)); n+=2
    return s
def atan(x):
    x=D(x)
    if x<0: return -atan(-x)
    if x>1: return PI/2-atan(1/x)
    if x>D("0.41421356237309504880168872420969807856967"): return PI/4+atan((x-1)/(x+1))
    s=0; t=x; n=1
    while abs(t)>D(10)**-85:
        s+=t/n; t=-t*x*x; n+=2
    return s
def todec(s,e,m): v=D(m)*D(2)**(e-BIAS-63); return -v if s else v
def enc_round(v):
    v=F(v)
    s=v<0; a=abs(v)
    e=a.numerator.bit_length()-a.denominator.bit_length()
    while F(2)**e>a: e-=1
    while F(2)**(e+1)<=a: e+=1
    sc=a*F(2)**(63-e); ip=sc.numerator//sc.denominator; fr=sc-ip
    if fr>F(1,2) or (fr==F(1,2) and ip&1): ip+=1
    if ip==1<<64: ip>>=1; e+=1
    return "%d:%04X:%016X"%(s,e+BIAS,ip)
def rnd(lo,hi):
    x=D(random.uniform(lo,hi))
    # round x to an f80 exactly representable value
    e=enc_round(x); s,ex,m=e.split(':'); return (int(s),int(ex,16),int(m,16)),e
out=[]
for i in range(300):
    (a,ae)=rnd(-3,3) if i%2 else rnd(-1000,1000)
    x=todec(*a)
    out.append("fsin %s - %s"%(ae,enc_round(sin(x))))
    out.append("fcos %s - %s"%(ae,enc_round(cos(x))))
    out.append("fptan %s - %s"%(ae,enc_round(sin(x)/cos(x))))
for i in range(300):
    (y,ye)=rnd(-10,10); (x,xe)=rnd(-10,10)
    yv=todec(*y); xv=todec(*x)
    r=atan(yv/xv)
    if xv<0: r = r+PI if yv>=0 else r-PI
    out.append("fpatan %s %s %s"%(xe,ye,enc_round(r)))
for i in range(300):
    (x,xe)=rnd(-1,1); xv=todec(*x)
    out.append("f2xm1 %s - %s"%(xe,enc_round((D(2)**xv)-1)))
for i in range(300):
    (x,xe)=rnd(0.001,1000); (y,ye)=rnd(-5,5)
    out.append("fyl2x %s %s %s"%(xe,ye,enc_round(todec(*y)*(todec(*x).ln()/D(2).ln()))))
    (x,xe)=rnd(-0.29,0.29)
    out.append("fyl2xp1 %s %s %s"%(xe,ye,enc_round(todec(*y)*((1+todec(*x)).ln()/D(2).ln()))))
open("tests/data/trans_vectors.txt","w").write("\n".join(out)+"\n")
print(len(out))
