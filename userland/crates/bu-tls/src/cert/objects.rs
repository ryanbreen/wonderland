//! The names of object identifiers: of what names of people and companies have, of extensions, of
//! what keys are for, and of algorithms. The standards that give the numbers give most of them more
//! than one name, and these are the two that `openssl list -objects` tells: a short and a long one.

/// The number, the short name, and the long name of each.
pub const OBJECTS: [(&str, &str, &str); 249] = [
    ("0.9.2342.19200300.100.1.1", "UID", "userId"),
    ("0.9.2342.19200300.100.1.3", "mail", "rfc822Mailbox"),
    (
        "0.9.2342.19200300.100.1.5",
        "favouriteDrink",
        "favouriteDrink",
    ),
    ("0.9.2342.19200300.100.1.25", "DC", "domainComponent"),
    (
        "0.9.2342.19200300.100.1.43",
        "friendlyCountryName",
        "friendlyCountryName",
    ),
    ("1.2.156.10197.1.401", "SM3", "sm3"),
    ("1.2.156.10197.1.501", "SM2-SM3", "SM2-with-SM3"),
    ("1.2.643.3.131.1.1", "INN", "INN"),
    ("1.2.643.100.1", "OGRN", "OGRN"),
    ("1.2.643.100.3", "SNILS", "SNILS"),
    (
        "1.2.643.100.111",
        "subjectSignTool",
        "Signing Tool of Subject",
    ),
    ("1.2.840.10040.4.1", "DSA", "dsaEncryption"),
    ("1.2.840.10040.4.3", "DSA-SHA1", "dsaWithSHA1"),
    ("1.2.840.10045.1.1", "prime-field", "prime-field"),
    ("1.2.840.10045.2.1", "id-ecPublicKey", "id-ecPublicKey"),
    ("1.2.840.10045.3.1.7", "prime256v1", "prime256v1"),
    ("1.2.840.10045.4.1", "ecdsa-with-SHA1", "ecdsa-with-SHA1"),
    (
        "1.2.840.10045.4.3",
        "ecdsa-with-Specified",
        "ecdsa-with-Specified",
    ),
    (
        "1.2.840.10045.4.3.1",
        "ecdsa-with-SHA224",
        "ecdsa-with-SHA224",
    ),
    (
        "1.2.840.10045.4.3.2",
        "ecdsa-with-SHA256",
        "ecdsa-with-SHA256",
    ),
    (
        "1.2.840.10045.4.3.3",
        "ecdsa-with-SHA384",
        "ecdsa-with-SHA384",
    ),
    (
        "1.2.840.10045.4.3.4",
        "ecdsa-with-SHA512",
        "ecdsa-with-SHA512",
    ),
    ("1.2.840.10046.2.1", "dhpublicnumber", "X9.42 DH"),
    ("1.2.840.113549.1.1.1", "rsaEncryption", "rsaEncryption"),
    ("1.2.840.113549.1.1.2", "RSA-MD2", "md2WithRSAEncryption"),
    ("1.2.840.113549.1.1.4", "RSA-MD5", "md5WithRSAEncryption"),
    ("1.2.840.113549.1.1.5", "RSA-SHA1", "sha1WithRSAEncryption"),
    ("1.2.840.113549.1.1.7", "RSAES-OAEP", "rsaesOaep"),
    ("1.2.840.113549.1.1.8", "MGF1", "mgf1"),
    ("1.2.840.113549.1.1.10", "RSASSA-PSS", "rsassaPss"),
    (
        "1.2.840.113549.1.1.11",
        "RSA-SHA256",
        "sha256WithRSAEncryption",
    ),
    (
        "1.2.840.113549.1.1.12",
        "RSA-SHA384",
        "sha384WithRSAEncryption",
    ),
    (
        "1.2.840.113549.1.1.13",
        "RSA-SHA512",
        "sha512WithRSAEncryption",
    ),
    (
        "1.2.840.113549.1.1.14",
        "RSA-SHA224",
        "sha224WithRSAEncryption",
    ),
    (
        "1.2.840.113549.1.1.15",
        "RSA-SHA512/224",
        "sha512-224WithRSAEncryption",
    ),
    (
        "1.2.840.113549.1.1.16",
        "RSA-SHA512/256",
        "sha512-256WithRSAEncryption",
    ),
    ("1.2.840.113549.1.3.1", "dhKeyAgreement", "dhKeyAgreement"),
    (
        "1.2.840.113549.1.5.3",
        "PBE-MD5-DES",
        "pbeWithMD5AndDES-CBC",
    ),
    (
        "1.2.840.113549.1.5.10",
        "PBE-SHA1-DES",
        "pbeWithSHA1AndDES-CBC",
    ),
    ("1.2.840.113549.1.5.12", "PBKDF2", "PBKDF2"),
    ("1.2.840.113549.1.5.13", "PBES2", "PBES2"),
    ("1.2.840.113549.1.5.14", "PBMAC1", "PBMAC1"),
    ("1.2.840.113549.1.7.1", "pkcs7-data", "pkcs7-data"),
    (
        "1.2.840.113549.1.7.2",
        "pkcs7-signedData",
        "pkcs7-signedData",
    ),
    (
        "1.2.840.113549.1.7.3",
        "pkcs7-envelopedData",
        "pkcs7-envelopedData",
    ),
    (
        "1.2.840.113549.1.7.5",
        "pkcs7-digestData",
        "pkcs7-digestData",
    ),
    (
        "1.2.840.113549.1.7.6",
        "pkcs7-encryptedData",
        "pkcs7-encryptedData",
    ),
    ("1.2.840.113549.1.9.1", "emailAddress", "emailAddress"),
    (
        "1.2.840.113549.1.9.2",
        "unstructuredName",
        "unstructuredName",
    ),
    ("1.2.840.113549.1.9.3", "contentType", "contentType"),
    ("1.2.840.113549.1.9.4", "messageDigest", "messageDigest"),
    ("1.2.840.113549.1.9.5", "signingTime", "signingTime"),
    (
        "1.2.840.113549.1.9.7",
        "challengePassword",
        "challengePassword",
    ),
    (
        "1.2.840.113549.1.9.8",
        "unstructuredAddress",
        "unstructuredAddress",
    ),
    ("1.2.840.113549.1.9.14", "extReq", "Extension Request"),
    ("1.2.840.113549.1.9.15", "SMIME-CAPS", "S/MIME Capabilities"),
    ("1.2.840.113549.1.9.16", "SMIME", "S/MIME"),
    ("1.2.840.113549.1.9.20", "friendlyName", "friendlyName"),
    ("1.2.840.113549.1.9.21", "localKeyID", "localKeyID"),
    (
        "1.2.840.113549.1.9.22.1",
        "x509Certificate",
        "x509Certificate",
    ),
    (
        "1.2.840.113549.1.12.1.1",
        "PBE-SHA1-RC4-128",
        "pbeWithSHA1And128BitRC4",
    ),
    (
        "1.2.840.113549.1.12.1.2",
        "PBE-SHA1-RC4-40",
        "pbeWithSHA1And40BitRC4",
    ),
    (
        "1.2.840.113549.1.12.1.3",
        "PBE-SHA1-3DES",
        "pbeWithSHA1And3-KeyTripleDES-CBC",
    ),
    (
        "1.2.840.113549.1.12.1.4",
        "PBE-SHA1-2DES",
        "pbeWithSHA1And2-KeyTripleDES-CBC",
    ),
    (
        "1.2.840.113549.1.12.1.5",
        "PBE-SHA1-RC2-128",
        "pbeWithSHA1And128BitRC2-CBC",
    ),
    (
        "1.2.840.113549.1.12.1.6",
        "PBE-SHA1-RC2-40",
        "pbeWithSHA1And40BitRC2-CBC",
    ),
    ("1.2.840.113549.1.12.10.1.1", "keyBag", "keyBag"),
    (
        "1.2.840.113549.1.12.10.1.2",
        "pkcs8ShroudedKeyBag",
        "pkcs8ShroudedKeyBag",
    ),
    ("1.2.840.113549.1.12.10.1.3", "certBag", "certBag"),
    ("1.2.840.113549.1.12.10.1.4", "crlBag", "crlBag"),
    ("1.2.840.113549.1.12.10.1.5", "secretBag", "secretBag"),
    (
        "1.2.840.113549.1.12.10.1.6",
        "safeContentsBag",
        "safeContentsBag",
    ),
    ("1.2.840.113549.2.5", "MD5", "md5"),
    ("1.2.840.113549.2.7", "hmacWithSHA1", "hmacWithSHA1"),
    ("1.2.840.113549.2.8", "hmacWithSHA224", "hmacWithSHA224"),
    ("1.2.840.113549.2.9", "hmacWithSHA256", "hmacWithSHA256"),
    ("1.2.840.113549.2.10", "hmacWithSHA384", "hmacWithSHA384"),
    ("1.2.840.113549.2.11", "hmacWithSHA512", "hmacWithSHA512"),
    ("1.2.840.113549.3.2", "RC2-CBC", "rc2-cbc"),
    ("1.2.840.113549.3.7", "DES-EDE3-CBC", "des-ede3-cbc"),
    (
        "1.3.6.1.4.1.311.2.1.14",
        "msExtReq",
        "Microsoft Extension Request",
    ),
    (
        "1.3.6.1.4.1.311.2.1.21",
        "msCodeInd",
        "Microsoft Individual Code Signing",
    ),
    (
        "1.3.6.1.4.1.311.2.1.22",
        "msCodeCom",
        "Microsoft Commercial Code Signing",
    ),
    (
        "1.3.6.1.4.1.311.10.3.1",
        "msCTLSign",
        "Microsoft Trust List Signing",
    ),
    (
        "1.3.6.1.4.1.311.10.3.3",
        "msSGC",
        "Microsoft Server Gated Crypto",
    ),
    (
        "1.3.6.1.4.1.311.10.3.4",
        "msEFS",
        "Microsoft Encrypted File System",
    ),
    ("1.3.6.1.4.1.311.17.1", "CSPName", "Microsoft CSP Name"),
    (
        "1.3.6.1.4.1.311.20.2.2",
        "msSmartcardLogin",
        "Microsoft Smartcard Login",
    ),
    (
        "1.3.6.1.4.1.311.20.2.3",
        "msUPN",
        "Microsoft User Principal Name",
    ),
    (
        "1.3.6.1.4.1.311.21.7",
        "ms-cert-templ",
        "Microsoft certificate template",
    ),
    (
        "1.3.6.1.4.1.311.21.10",
        "ms-app-policies",
        "Microsoft Application Policies Extension",
    ),
    (
        "1.3.6.1.4.1.311.25.2",
        "ms-ntds-sec-ext",
        "Microsoft NTDS CA Extension",
    ),
    (
        "1.3.6.1.4.1.311.60.2.1.1",
        "jurisdictionL",
        "jurisdictionLocalityName",
    ),
    (
        "1.3.6.1.4.1.311.60.2.1.2",
        "jurisdictionST",
        "jurisdictionStateOrProvinceName",
    ),
    (
        "1.3.6.1.4.1.311.60.2.1.3",
        "jurisdictionC",
        "jurisdictionCountryName",
    ),
    (
        "1.3.6.1.4.1.11129.2.4.2",
        "ct_precert_scts",
        "CT Precertificate SCTs",
    ),
    (
        "1.3.6.1.4.1.11129.2.4.3",
        "ct_precert_poison",
        "CT Precertificate Poison",
    ),
    (
        "1.3.6.1.4.1.11129.2.4.4",
        "ct_precert_signer",
        "CT Precertificate Signer",
    ),
    ("1.3.6.1.4.1.11591.4.11", "id-scrypt", "scrypt"),
    ("1.3.6.1.5.2.3.4", "pkInitClientAuth", "PKINIT Client Auth"),
    ("1.3.6.1.5.2.3.5", "pkInitKDC", "Signing KDC Response"),
    (
        "1.3.6.1.5.5.7.1.1",
        "authorityInfoAccess",
        "Authority Information Access",
    ),
    ("1.3.6.1.5.5.7.1.2", "biometricInfo", "Biometric Info"),
    ("1.3.6.1.5.5.7.1.3", "qcStatements", "qcStatements"),
    (
        "1.3.6.1.5.5.7.1.11",
        "subjectInfoAccess",
        "Subject Information Access",
    ),
    (
        "1.3.6.1.5.5.7.1.14",
        "proxyCertInfo",
        "Proxy Certificate Information",
    ),
    ("1.3.6.1.5.5.7.1.24", "tlsfeature", "TLS Feature"),
    ("1.3.6.1.5.5.7.2.1", "id-qt-cps", "Policy Qualifier CPS"),
    (
        "1.3.6.1.5.5.7.2.2",
        "id-qt-unotice",
        "Policy Qualifier User Notice",
    ),
    (
        "1.3.6.1.5.5.7.3.1",
        "serverAuth",
        "TLS Web Server Authentication",
    ),
    (
        "1.3.6.1.5.5.7.3.2",
        "clientAuth",
        "TLS Web Client Authentication",
    ),
    ("1.3.6.1.5.5.7.3.3", "codeSigning", "Code Signing"),
    ("1.3.6.1.5.5.7.3.4", "emailProtection", "E-mail Protection"),
    ("1.3.6.1.5.5.7.3.5", "ipsecEndSystem", "IPSec End System"),
    ("1.3.6.1.5.5.7.3.6", "ipsecTunnel", "IPSec Tunnel"),
    ("1.3.6.1.5.5.7.3.7", "ipsecUser", "IPSec User"),
    ("1.3.6.1.5.5.7.3.8", "timeStamping", "Time Stamping"),
    ("1.3.6.1.5.5.7.3.9", "OCSPSigning", "OCSP Signing"),
    (
        "1.3.6.1.5.5.7.3.17",
        "ipsecIKE",
        "ipsec Internet Key Exchange",
    ),
    ("1.3.6.1.5.5.7.3.21", "secureShellClient", "SSH Client"),
    ("1.3.6.1.5.5.7.3.22", "secureShellServer", "SSH Server"),
    ("1.3.6.1.5.5.7.48.1", "OCSP", "OCSP"),
    (
        "1.3.6.1.5.5.7.48.1.1",
        "basicOCSPResponse",
        "Basic OCSP Response",
    ),
    ("1.3.6.1.5.5.7.48.1.2", "Nonce", "OCSP Nonce"),
    ("1.3.6.1.5.5.7.48.1.5", "noCheck", "OCSP No Check"),
    (
        "1.3.6.1.5.5.7.48.1.7",
        "serviceLocator",
        "OCSP Service Locator",
    ),
    ("1.3.6.1.5.5.7.48.2", "caIssuers", "CA Issuers"),
    ("1.3.6.1.5.5.7.48.3", "ad_timestamping", "AD Time Stamping"),
    ("1.3.6.1.5.5.7.48.5", "caRepository", "CA Repository"),
    ("1.3.14.3.2.26", "SHA1", "sha1"),
    ("1.3.36.3.3.2.8.1.1.7", "brainpoolP256r1", "brainpoolP256r1"),
    (
        "1.3.36.3.3.2.8.1.1.11",
        "brainpoolP384r1",
        "brainpoolP384r1",
    ),
    (
        "1.3.36.3.3.2.8.1.1.13",
        "brainpoolP512r1",
        "brainpoolP512r1",
    ),
    ("1.3.101.110", "X25519", "X25519"),
    ("1.3.101.111", "X448", "X448"),
    ("1.3.101.112", "ED25519", "ED25519"),
    ("1.3.101.113", "ED448", "ED448"),
    ("1.3.132.0.10", "secp256k1", "secp256k1"),
    ("1.3.132.0.34", "secp384r1", "secp384r1"),
    ("1.3.132.0.35", "secp521r1", "secp521r1"),
    ("2.5.4.3", "CN", "commonName"),
    ("2.5.4.4", "SN", "surname"),
    ("2.5.4.5", "serialNumber", "serialNumber"),
    ("2.5.4.6", "C", "countryName"),
    ("2.5.4.7", "L", "localityName"),
    ("2.5.4.8", "ST", "stateOrProvinceName"),
    ("2.5.4.9", "street", "streetAddress"),
    ("2.5.4.10", "O", "organizationName"),
    ("2.5.4.11", "OU", "organizationalUnitName"),
    ("2.5.4.12", "title", "title"),
    ("2.5.4.13", "description", "description"),
    ("2.5.4.14", "searchGuide", "searchGuide"),
    ("2.5.4.15", "businessCategory", "businessCategory"),
    ("2.5.4.16", "postalAddress", "postalAddress"),
    ("2.5.4.17", "postalCode", "postalCode"),
    ("2.5.4.18", "postOfficeBox", "postOfficeBox"),
    (
        "2.5.4.19",
        "physicalDeliveryOfficeName",
        "physicalDeliveryOfficeName",
    ),
    ("2.5.4.20", "telephoneNumber", "telephoneNumber"),
    ("2.5.4.21", "telexNumber", "telexNumber"),
    (
        "2.5.4.23",
        "facsimileTelephoneNumber",
        "facsimileTelephoneNumber",
    ),
    ("2.5.4.31", "member", "member"),
    ("2.5.4.32", "owner", "owner"),
    ("2.5.4.34", "seeAlso", "seeAlso"),
    ("2.5.4.35", "userPassword", "userPassword"),
    ("2.5.4.36", "userCertificate", "userCertificate"),
    ("2.5.4.37", "cACertificate", "cACertificate"),
    (
        "2.5.4.38",
        "authorityRevocationList",
        "authorityRevocationList",
    ),
    (
        "2.5.4.39",
        "certificateRevocationList",
        "certificateRevocationList",
    ),
    ("2.5.4.40", "crossCertificatePair", "crossCertificatePair"),
    ("2.5.4.41", "name", "name"),
    ("2.5.4.42", "GN", "givenName"),
    ("2.5.4.43", "initials", "initials"),
    ("2.5.4.44", "generationQualifier", "generationQualifier"),
    ("2.5.4.45", "x500UniqueIdentifier", "x500UniqueIdentifier"),
    ("2.5.4.46", "dnQualifier", "dnQualifier"),
    ("2.5.4.49", "distinguishedName", "distinguishedName"),
    ("2.5.4.50", "uniqueMember", "uniqueMember"),
    ("2.5.4.51", "houseIdentifier", "houseIdentifier"),
    ("2.5.4.52", "supportedAlgorithms", "supportedAlgorithms"),
    ("2.5.4.53", "deltaRevocationList", "deltaRevocationList"),
    ("2.5.4.54", "dmdName", "dmdName"),
    ("2.5.4.65", "pseudonym", "pseudonym"),
    ("2.5.4.72", "role", "role"),
    (
        "2.5.4.97",
        "organizationIdentifier",
        "organizationIdentifier",
    ),
    ("2.5.4.98", "c3", "countryCode3c"),
    ("2.5.4.99", "n3", "countryCode3n"),
    ("2.5.4.100", "dnsName", "dnsName"),
    (
        "2.5.29.9",
        "subjectDirectoryAttributes",
        "X509v3 Subject Directory Attributes",
    ),
    (
        "2.5.29.14",
        "subjectKeyIdentifier",
        "X509v3 Subject Key Identifier",
    ),
    ("2.5.29.15", "keyUsage", "X509v3 Key Usage"),
    (
        "2.5.29.16",
        "privateKeyUsagePeriod",
        "X509v3 Private Key Usage Period",
    ),
    (
        "2.5.29.17",
        "subjectAltName",
        "X509v3 Subject Alternative Name",
    ),
    (
        "2.5.29.18",
        "issuerAltName",
        "X509v3 Issuer Alternative Name",
    ),
    ("2.5.29.19", "basicConstraints", "X509v3 Basic Constraints"),
    ("2.5.29.20", "crlNumber", "X509v3 CRL Number"),
    ("2.5.29.21", "CRLReason", "X509v3 CRL Reason Code"),
    ("2.5.29.23", "holdInstructionCode", "Hold Instruction Code"),
    ("2.5.29.24", "invalidityDate", "Invalidity Date"),
    ("2.5.29.27", "deltaCRL", "X509v3 Delta CRL Indicator"),
    (
        "2.5.29.28",
        "issuingDistributionPoint",
        "X509v3 Issuing Distribution Point",
    ),
    (
        "2.5.29.29",
        "certificateIssuer",
        "X509v3 Certificate Issuer",
    ),
    ("2.5.29.30", "nameConstraints", "X509v3 Name Constraints"),
    (
        "2.5.29.31",
        "crlDistributionPoints",
        "X509v3 CRL Distribution Points",
    ),
    (
        "2.5.29.32",
        "certificatePolicies",
        "X509v3 Certificate Policies",
    ),
    ("2.5.29.32.0", "anyPolicy", "X509v3 Any Policy"),
    ("2.5.29.33", "policyMappings", "X509v3 Policy Mappings"),
    (
        "2.5.29.35",
        "authorityKeyIdentifier",
        "X509v3 Authority Key Identifier",
    ),
    (
        "2.5.29.36",
        "policyConstraints",
        "X509v3 Policy Constraints",
    ),
    ("2.5.29.37", "extendedKeyUsage", "X509v3 Extended Key Usage"),
    (
        "2.5.29.37.0",
        "anyExtendedKeyUsage",
        "Any Extended Key Usage",
    ),
    ("2.5.29.46", "freshestCRL", "X509v3 Freshest CRL"),
    ("2.5.29.54", "inhibitAnyPolicy", "X509v3 Inhibit Any Policy"),
    ("2.5.29.55", "targetInformation", "X509v3 AC Targeting"),
    ("2.5.29.56", "noRevAvail", "X509v3 No Revocation Available"),
    ("2.16.840.1.101.3.4.1.2", "AES-128-CBC", "aes-128-cbc"),
    ("2.16.840.1.101.3.4.1.6", "id-aes128-GCM", "aes-128-gcm"),
    ("2.16.840.1.101.3.4.1.22", "AES-192-CBC", "aes-192-cbc"),
    ("2.16.840.1.101.3.4.1.26", "id-aes192-GCM", "aes-192-gcm"),
    ("2.16.840.1.101.3.4.1.42", "AES-256-CBC", "aes-256-cbc"),
    ("2.16.840.1.101.3.4.1.46", "id-aes256-GCM", "aes-256-gcm"),
    ("2.16.840.1.101.3.4.2.1", "SHA256", "sha256"),
    ("2.16.840.1.101.3.4.2.2", "SHA384", "sha384"),
    ("2.16.840.1.101.3.4.2.3", "SHA512", "sha512"),
    ("2.16.840.1.101.3.4.2.4", "SHA224", "sha224"),
    ("2.16.840.1.101.3.4.2.5", "SHA512-224", "sha512-224"),
    ("2.16.840.1.101.3.4.2.6", "SHA512-256", "sha512-256"),
    ("2.16.840.1.101.3.4.2.7", "SHA3-224", "sha3-224"),
    ("2.16.840.1.101.3.4.2.8", "SHA3-256", "sha3-256"),
    ("2.16.840.1.101.3.4.2.9", "SHA3-384", "sha3-384"),
    ("2.16.840.1.101.3.4.2.10", "SHA3-512", "sha3-512"),
    ("2.16.840.1.101.3.4.2.11", "SHAKE128", "shake128"),
    ("2.16.840.1.101.3.4.2.12", "SHAKE256", "shake256"),
    (
        "2.16.840.1.101.3.4.3.1",
        "dsa_with_SHA224",
        "dsa_with_SHA224",
    ),
    (
        "2.16.840.1.101.3.4.3.2",
        "dsa_with_SHA256",
        "dsa_with_SHA256",
    ),
    ("2.16.840.1.101.3.4.3.17", "id-ml-dsa-44", "ML-DSA-44"),
    ("2.16.840.1.101.3.4.3.18", "id-ml-dsa-65", "ML-DSA-65"),
    ("2.16.840.1.101.3.4.3.19", "id-ml-dsa-87", "ML-DSA-87"),
    ("2.16.840.1.101.3.4.4.1", "id-alg-ml-kem-512", "ML-KEM-512"),
    ("2.16.840.1.101.3.4.4.2", "id-alg-ml-kem-768", "ML-KEM-768"),
    (
        "2.16.840.1.101.3.4.4.3",
        "id-alg-ml-kem-1024",
        "ML-KEM-1024",
    ),
    ("2.16.840.1.113730.1.1", "nsCertType", "Netscape Cert Type"),
    ("2.16.840.1.113730.1.2", "nsBaseUrl", "Netscape Base Url"),
    (
        "2.16.840.1.113730.1.3",
        "nsRevocationUrl",
        "Netscape Revocation Url",
    ),
    (
        "2.16.840.1.113730.1.4",
        "nsCaRevocationUrl",
        "Netscape CA Revocation Url",
    ),
    (
        "2.16.840.1.113730.1.7",
        "nsRenewalUrl",
        "Netscape Renewal Url",
    ),
    (
        "2.16.840.1.113730.1.8",
        "nsCaPolicyUrl",
        "Netscape CA Policy Url",
    ),
    (
        "2.16.840.1.113730.1.12",
        "nsSslServerName",
        "Netscape SSL Server Name",
    ),
    ("2.16.840.1.113730.1.13", "nsComment", "Netscape Comment"),
    (
        "2.16.840.1.113730.4.1",
        "nsSGC",
        "Netscape Server Gated Crypto",
    ),
];

/// An object identifier in numbers (X.690 section 8.19).
pub fn dotted(oid: &[u8]) -> String {
    let mut out = String::new();
    let mut value = 0u128;
    for byte in oid {
        value = (value << 7) | u128::from(byte & 127);
        if byte & 128 != 0 {
            continue;
        }
        if out.is_empty() {
            let first = (value / 40).min(2);
            out = format!("{first}.{}", value - 40 * first);
        } else {
            out += &format!(".{value}");
        }
        value = 0;
    }
    out
}
/// The other way: the bytes for numbers with periods between them, or None for what is no
/// identifier.
pub fn encoded(numbers: &str) -> Option<Vec<u8>> {
    let digits = |part: &str| part.bytes().all(|b| b.is_ascii_digit());
    let mut parts = numbers
        .split('.')
        .map(|part| part.parse::<u64>().ok().filter(|_| digits(part)));
    let (first, second) = (parts.next()??, parts.next()??);
    if first > 2 || first < 2 && second > 39 {
        return None;
    }
    let mut out = Vec::new();
    let mut add = |value: u64| {
        let sevens = (64 - value.leading_zeros() as usize).div_ceil(7).max(1);
        for at in (0..sevens).rev() {
            out.push((value >> (7 * at)) as u8 & 127 | if at > 0 { 128 } else { 0 });
        }
    };
    add(second.checked_add(40 * first)?);
    for part in parts {
        add(part?);
    }
    Some(out)
}
/// The short name, or the numbers of what has none here.
pub fn short(oid: &[u8]) -> String {
    find(oid, |own| own.1)
}
/// The long name, or the numbers.
pub fn long(oid: &[u8]) -> String {
    find(oid, |own| own.2)
}
fn find(
    oid: &[u8],
    name: fn(&(&'static str, &'static str, &'static str)) -> &'static str,
) -> String {
    let number = dotted(oid);
    let own = OBJECTS.iter().find(|own| own.0 == number);
    own.map_or(number, |own| name(own).into())
}
/// The identifier that has this name, short or long, or these numbers.
pub fn named(name: &str) -> Option<Vec<u8>> {
    let own = OBJECTS.iter().find(|own| own.1 == name);
    let own = own.or_else(|| OBJECTS.iter().find(|own| own.2 == name));
    encoded(own.map_or(name, |own| own.0))
}

#[test]
fn numbers_both_ways() {
    for (raw, numbers) in [
        (
            &b"\x2a\x86\x48\x86\xf7\x0d\x01\x01\x0b"[..],
            "1.2.840.113549.1.1.11",
        ),
        (b"\x88\x37", "2.999"),
    ] {
        assert_eq!(dotted(raw), numbers);
        assert_eq!(encoded(numbers).as_deref(), Some(raw));
    }
    for wrong in [
        "",
        "1",
        "3.1",
        "1.40",
        "1.2.",
        "1.2.x",
        "1.+2",
        "1.2.99999999999999999999",
    ] {
        assert_eq!(encoded(wrong), None, "{wrong}");
    }
    for (number, short, long) in OBJECTS {
        assert_eq!(dotted(&encoded(number).unwrap()), number);
        assert_eq!(dotted(&named(short).unwrap()), number, "{short}");
        assert!(named(long).is_some());
    }
}
