# qobuz-soundtouch

**Qobuz Connect pour les enceintes Bose SoundTouch.** On choisit la musique dans l'app Qobuz
officielle (iPhone, Android, ordinateur) et elle joue sur la SoundTouch, qui télécharge
elle-même le FLAC chez Qobuz, comme le faisait Spotify Connect.

*English: [README.md](README.md). La documentation détaillée (`docs/`) est en anglais ; ce
fichier en reprend l'essentiel.*

- L'enceinte apparaît dans les apps Qobuz comme un appareil Qobuz Connect normal (« Salon »).
- Sur l'enceinte, c'est une source native : titre, artiste et pochette à l'écran ; boutons de
  l'enceinte (lecture/pause/suivant/précédent) et volume dans les deux sens.
- L'enceinte télécharge l'audio elle-même (FLAC 16 bits/44,1 kHz sur le CDN Qobuz) ; le démon
  n'échange que des messages de contrôle.
- Deux modes : sur une petite machine Linux du réseau (VM, NAS, Raspberry Pi), ou
  **directement sur l'enceinte** (mode autonome : binaire de ~4 Mo, ~5 Mo de mémoire).

> **Non officiel.** Sans lien avec Qobuz ni Bose. Utilise le protocole Connect privé de Qobuz
> et un protocole interne Bose rétro-conçu ; l'un ou l'autre peut changer, et un client non
> officiel peut enfreindre les conditions d'utilisation de Qobuz (un précédent client libre,
> QBZ, a été retiré à la demande de Qobuz). À utiliser à vos risques, avec votre abonnement.

## État

Testé sur une **SoundTouch 20, firmware 27.0.6**, après l'arrêt du cloud Bose (mai 2026), avec
[AfterTouch](https://github.com/gesellix/Bose-SoundTouch) en remplacement du cloud : lecture,
pause/reprise, déplacement dans le morceau, suivant/précédent, volume, boutons de l'enceinte,
métadonnées et pochette, depuis l'app Qobuz iPhone. Les autres SoundTouch au même logiciel
(10, 30, Portable…) devraient fonctionner mais n'ont pas été testées.

Limites : qualité CD au maximum (l'enceinte ne décode ni le 24 bits ni au-delà de 48 kHz),
~2 s de blanc entre les morceaux, pas de groupes multiroom SoundTouch.

## Prérequis

- Une SoundTouch sur le réseau et un abonnement Qobuz (un essai suffit).
- Pour compiler : Rust ≥ 1.85 ; pour les binaires statiques, `cargo-zigbuild` + zig (`tools/build.sh`).
- Pour obtenir le jeton : Python 3 et un navigateur sur la même machine.
- Mode autonome, réglages de l'enceinte et sauvegarde : accès **root en SSH** à l'enceinte
  (voir [docs/TROUBLESHOOTING.md](docs/TROUBLESHOOTING.md#getting-root-ssh-on-the-speaker)).
  **Faites d'abord une sauvegarde** : `tools/soundtouch-backup.sh <ip-enceinte>` (~460 Mo,
  lecture seule ; elle contient votre clé Wi-Fi, gardez-la privée).

## Installation rapide

```bash
# 1. Compiler (binaire x86_64 statique pour une VM + binaire ARMv7 pour l'enceinte)
tools/build.sh all

# 2. Connecter le compte Qobuz (connexion sur qobuz.com dans le navigateur)
python3 tools/qobuz_auth.py login
python3 tools/qobuz_auth.py env --host <ip-enceinte> --name "Salon" > salon.env
chmod 600 salon.env            # contient votre jeton Qobuz

# 3a. Sur une VM / un NAS / un Pi, DANS LE MÊME /24 QUE L'ENCEINTE
scp daemon/target/x86_64-unknown-linux-musl/speaker/qobuz-soundtouch salon.env deploy/vm/* machine:
ssh machine sudo ./install.sh qobuz-soundtouch salon.env main
#    → service systemd qobuz-soundtouch@main ; journaux : journalctl -u qobuz-soundtouch@main

# 3b. OU directement sur l'enceinte (générez le .env avec --host 127.0.0.1)
deploy/speaker/install.sh <ip-enceinte> salon.env
#    → /mnt/nv/qobuz/, lancé et surveillé par le superviseur Bose (shepherdd) ;
#      journaux : ssh root@<ip-enceinte> 'logread | grep qobuz'

# 4. Dans l'app Qobuz : sélecteur d'appareil → « Salon »
```

Ne faites jamais tourner les deux modes en même temps avec le même `.env`.
Désinstaller le mode autonome : `deploy/speaker/uninstall.sh <ip-enceinte> [instance] [--purge]`.

## Connexion du compte Qobuz

- Qobuz n'accepte plus la connexion par mot de passe pour les clients tiers : `qobuz_auth.py
  login` utilise la même page de connexion que le lecteur web. Vous vous connectez sur
  qobuz.com, qui renvoie votre navigateur vers un mini-serveur local
  (`http://127.0.0.1:53682/callback`) avec un code à usage unique, échangé contre un jeton.
  Le mot de passe ne passe que par qobuz.com.
- Le jeton est enregistré dans `~/.config/qobuz-soundtouch/session.json` (600) et copié dans
  le `.env` : traitez-le comme un mot de passe.
- **Depuis un navigateur (le plus simple)** : avec `QOBUZ_LOGIN_PORT=8001` dans le `.env`, la page
  `http://<ip-enceinte>:8001/` montre le compte utilisé et un bouton **« Se connecter à Qobuz »** :
  connexion sur qobuz.com, retour automatique sur la page, le démon enregistre le nouveau jeton
  et redémarre (~10 s). Si le retour échoue (page d'erreur avec `code_autorisation=…` dans
  l'adresse), on colle cette adresse dans la page. Le jeton va dans `<instance>.token`, qui
  passe avant celui du `.env` (supprimez-le pour revenir au `.env`). Pratique quand le jeton
  expire ou pour la famille (plusieurs comptes, voir plus bas) ; mais toute personne du réseau
  local qui ouvre la page peut ajouter, changer ou retirer un compte. Désactivée par défaut.
- **Pour le compte de quelqu'un d'autre depuis votre ordinateur**, donnez-lui son propre
  dossier de session, sinon votre session est remplacée (un `.env` déjà généré, lui, continue
  de marcher) :

  ```bash
  python3 tools/qobuz_auth.py --conf ~/.config/qobuz-soundtouch-alice login
  python3 tools/qobuz_auth.py --conf ~/.config/qobuz-soundtouch-alice whoami   # vérifier que c'est SON compte
  ```
- **Si la personne n'est pas devant votre ordinateur** : `login --paste`. Envoyez-lui l'adresse
  `https://www.qobuz.com/signin/oauth?...` affichée ; elle se connecte avec **son** compte sur
  n'importe quel appareil, son navigateur affiche ensuite une erreur de connexion sur
  `http://127.0.0.1:53682/callback?code_autorisation=...` (c'est normal) ; elle vous renvoie
  cette adresse et vous la collez à l'invite `address or code>`. Faites-le vite (code à usage
  unique et de courte durée), et seulement entre personnes de confiance : ce code devient un
  jeton sur son compte.
- Jeton expiré (l'enceinte disparaît de l'app, `qobuz_auth.py whoami` échoue) : refaire
  `login`, régénérer le `.env` **en gardant le même UUID** (`--uuid <ancien>`), redémarrer.
- L'appareil n'apparaît que dans les apps connectées **au même compte** que le jeton. La
  découverte passe par les serveurs Qobuz : téléphone et enceinte n'ont pas besoin d'être sur
  le même réseau.

Détails : [docs/QOBUZ-ACCOUNT.md](docs/QOBUZ-ACCOUNT.md).

## Utilisation en famille

- **Un compte partagé** (le plus simple) : tout le monde se connecte à l'app Qobuz avec le même
  compte et voit l'enceinte. Comme la plupart des services, Qobuz n'autorise normalement
  qu'une lecture à la fois par compte.
- **Un compte par personne** (offre Qobuz Famille) : un appareil Qobuz Connect appartient au
  compte dont il utilise le jeton ; il est invisible dans l'app des autres comptes. **Un seul
  démon sert plusieurs comptes** (6 au maximum, `QOBUZ_MAX_ACCOUNTS`) : chaque compte a son
  appareil dans ses propres apps, mais tous partagent **une seule** source sur l'enceinte. **Le
  dernier qui lance (ou reprend) la lecture prend l'enceinte, l'autre est mis en pause.** Le
  plus simple : la page de connexion (`QOBUZ_LOGIN_PORT`) liste les comptes, avec **« Ajouter
  un compte »**, « Changer de compte » et « Retirer » ; chacun se connecte sur qobuz.com avec
  son compte. Jetons : compte 1 dans `<instance>.token`, les suivants dans
  `<instance>.accounts/<n>.token`. Mémoire : ≈ +1,8 Mo par compte sur l'enceinte (contre
  ≈ 2,8 Mo pour un démon séparé). Testé sur l'enceinte avec le même compte chargé deux fois
  (bascule dans les deux sens) ; pas encore avec deux comptes différents.
- **Plusieurs enceintes** : une instance par enceinte (IP, nom et UUID différents).
- À savoir : une instance qui (re)démarre se déclare appareil actif du compte ; si quelqu'un
  écoutait sur un autre appareil de ce compte à ce moment, l'app bascule sur l'enceinte (en pause).

## AfterTouch sur l'enceinte : port 80 et lien vers la page Qobuz

- `AFTERTOUCH_LAN_PORT=80` dans `aftertouch.conf` : l'interface d'AfterTouch répond sur
  `http://<ip-enceinte>/` (le serveur Bose du port 80, page « Access Point Setup » et export de
  journaux pour le support, n'est alors plus joignable depuis le réseau ; retour : `none`).
- `tools/aftertouch-qobuz-link.py` (facultatif, non officiel) ajoute un lien « Compte Qobuz » en
  haut de la page d'accueil d'AfterTouch, vers la page de connexion. Détails et limites :
  [docs/SPEAKER-RESOURCES.md](docs/SPEAKER-RESOURCES.md).

## Mémoire et éléments à éteindre sur l'enceinte

SoundTouch 20 : processeur ARMv7 à ~600 MHz, **120 Mo de RAM sans swap**, ~52 Mo disponibles
au repos. Le démon y occupe **~5 Mo**.

| Démon Bose | Mémoire libérée | Rôle | Éteindre ? |
|---|---|---|---|
| TPDA | ~2 Mo | Alexa ; depuis l'arrêt du cloud, il réessaie 10 fois/s et noie le journal | ✅ recommandé |
| IoT | 2,9 Mo | lien vers le cloud IoT Bose (mort) | ✅ |
| BTLESetup | 1,8 Mo | configuration initiale en Bluetooth LE | ✅ |
| SoftwareUpdate | 1,3 Mo | mises à jour Bose (il n'y en aura plus) | ✅ |
| UpnpSource | 3,1 Mo | parcourir un NAS DLNA (« Stored Music ») | ⚠️ si pas de NAS |
| Bluetooth + SS1BTPM | 2,3 Mo | lecture Bluetooth depuis un téléphone | ⚠️ si jamais utilisé |
| APServer, BoseApp, STSCertified, NetManager, WebServer, LegacyProduct, CLIServer… | — | audio, cœur, sources, réseau, récupération | ❌ jamais |

Le lot sûr libère ~6 Mo (~11 Mo avec UpnpSource et Bluetooth). Sur notre enceinte, éteindre
TPDA a fait passer la charge de 1,1 à 0,15.

```bash
deploy/speaker/disable-daemons.sh <ip>         TPDA IoT BTLESetup SoftwareUpdate   # essai à blanc
deploy/speaker/disable-daemons.sh <ip> --apply TPDA IoT BTLESetup SoftwareUpdate   # appliquer
deploy/speaker/disable-daemons.sh <ip> --apply --none                              # tout rallumer
```

Tout se fait dans `/mnt/nv/shepherd/` (partition persistante) : si ce dossier existe, le
démarrage Bose l'utilise à la place des listes d'origine, et le système en lecture seule n'est
jamais modifié. Retour complet : `rm -r /mnt/nv/shepherd` puis redémarrage.

Flash : `/mnt/nv` fait 31,6 Mo (~27 Mo libres) et accueille le mode autonome (~4 Mo). AfterTouch
peut lui aussi tourner sur l'enceinte (~15-18 Mo de flash, ~18 Mo de RAM mesurés sur x86) : les
deux tiennent, plus confortablement avec le lot sûr éteint.
Détails et chiffres : [docs/SPEAKER-RESOURCES.md](docs/SPEAKER-RESOURCES.md).

## Dépannage

Journaux, vérifications rapides (`curl <ip>:8090/sources`), symptômes connus (pare-feu de
l'enceinte limité à son /24, source `UNAVAILABLE`, volume plafonné, blancs entre morceaux…) :
[docs/TROUBLESHOOTING.md](docs/TROUBLESHOOTING.md).

## Crédits et licence

- [qconnect](https://github.com/ahcm/qconnect) d'Andreas Hauser (EUPL-1.2), basé sur les crates
  qconnect du projet QBZ de vicrodh.
- [AfterTouch / Bose-SoundTouch](https://github.com/gesellix/Bose-SoundTouch) de gesellix.

Licence **EUPL-1.2** (`LICENSE`), comme le code dont il dérive.
