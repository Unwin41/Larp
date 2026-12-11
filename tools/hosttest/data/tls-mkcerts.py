import sys, os, datetime, ipaddress
from cryptography import x509
from cryptography.x509.oid import NameOID
from cryptography.hazmat.primitives import hashes, serialization
from cryptography.hazmat.primitives.asymmetric import rsa, ec
d = sys.argv[1]
now = datetime.datetime.now(datetime.timezone.utc)
def name(cn): return x509.Name([x509.NameAttribute(NameOID.COMMON_NAME, cn), x509.NameAttribute(NameOID.ORGANIZATION_NAME, "Larp Test")])
def key(kind):
    if kind == "rsa": return rsa.generate_private_key(public_exponent=65537, key_size=2048)
    if kind == "p256": return ec.generate_private_key(ec.SECP256R1())
    return ec.generate_private_key(ec.SECP384R1())
def cert(subj, issuer, pub, signer, ca, sans=None, nb=None, na=None, h=hashes.SHA256()):
    b = (x509.CertificateBuilder().subject_name(name(subj)).issuer_name(name(issuer)).public_key(pub)
         .serial_number(x509.random_serial_number())
         .not_valid_before(nb or now - datetime.timedelta(days=1)).not_valid_after(na or now + datetime.timedelta(days=30))
         .add_extension(x509.BasicConstraints(ca=ca, path_length=None), critical=True))
    if ca:
        b = b.add_extension(x509.KeyUsage(False, False, False, False, False, True, True, False, False), critical=True)
    if sans:
        b = b.add_extension(x509.SubjectAlternativeName(sans), critical=False)
    return b.sign(signer, h)
def pem(c): return c.public_bytes(serialization.Encoding.PEM)
def kpem(k): return k.private_bytes(serialization.Encoding.PEM, serialization.PrivateFormat.PKCS8, serialization.NoEncryption())
sans = [x509.DNSName("larp.test"), x509.DNSName("*.larp.test"), x509.IPAddress(ipaddress.ip_address("10.0.2.2"))]
for rootk, interk, leafk in [("rsa", "p384", "rsa"), ("p384", "p256", "p256"), ("rsa", "rsa", "p384")]:
    tag = f"{rootk}-{interk}-{leafk}"
    rk, ik, lk = key(rootk), key(interk), key(leafk)
    root = cert("Larp Test Kok " + tag, "Larp Test Kok " + tag, rk.public_key(), rk, True, h=hashes.SHA384())
    inter = cert("Larp Test Ara " + tag, "Larp Test Kok " + tag, ik.public_key(), rk, True)
    leaf = cert("larp.test", "Larp Test Ara " + tag, lk.public_key(), ik, False, sans)
    open(f"{d}/{tag}.root.pem", "wb").write(pem(root))
    open(f"{d}/{tag}.chain.pem", "wb").write(pem(leaf) + pem(inter))
    open(f"{d}/{tag}.leaf.pem", "wb").write(pem(leaf))
    open(f"{d}/{tag}.inter.pem", "wb").write(pem(inter))
    open(f"{d}/{tag}.key.pem", "wb").write(kpem(lk))
# süresi dolmuş sertifika
rk, lk = key("p256"), key("p256")
root = cert("Larp Eski Kok", "Larp Eski Kok", rk.public_key(), rk, True)
leaf = cert("larp.test", "Larp Eski Kok", lk.public_key(), rk, False, sans, nb=now - datetime.timedelta(days=60), na=now - datetime.timedelta(days=2))
open(f"{d}/old.root.pem", "wb").write(pem(root)); open(f"{d}/old.chain.pem", "wb").write(pem(leaf)); open(f"{d}/old.key.pem", "wb").write(kpem(lk))
