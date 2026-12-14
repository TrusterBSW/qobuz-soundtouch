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
  expire ou pour la famille ; mais toute personne du réseau local qui ouvre la page peut mettre
  son propre compte. Désactivée par défaut, un port par instance.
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
  compte dont il utilise le jeton ; l'instance qui tourne avec votre jeton est invisible dans
  l'app de votre sœur, et inversement. Il faut donc **une instance du démon par compte**, la
  vôtre comprise (la première installée est la vôtre, chaque personne en plus en ajoute une). Chaque
  instance a son jeton, son UUID, son nom (« Salon (Alice) ») et, sur la même enceinte, **des
  noms de source différents** (`--source QOBUZ_ALICE --account QobuzAlice`). Deux instances
  avec les mêmes noms se font tomber mutuellement.

  ```bash
  python3 tools/qobuz_auth.py --conf ~/.config/qobuz-soundtouch-alice login     # ou login --paste
  python3 tools/qobuz_auth.py --conf ~/.config/qobuz-soundtouch-alice env --host <ip> \
          --name "Salon (Alice)" --source QOBUZ_ALICE --account QobuzAlice > alice.env
  sudo ./install.sh qobuz-soundtouch alice.env alice         # VM : service qobuz-soundtouch@alice
  deploy/speaker/install.sh <ip> alice.env alice             # ou sur l'enceinte
  ```

  L'enceinte ne joue qu'une source à la fois : le dernier qui lance la lecture prend la main.
  Chaque instance coûte ~5 Mo de mémoire sur l'enceinte (~6 Mo sur une VM). L'enregistrement
  de plusieurs instances côte à côte est testé ; la bascule entre plusieurs vrais comptes ne
  l'est pas.
- **Plusieurs enceintes** : une instance par enceinte (IP, nom et UUID différents).
- À savoir : une instance qui (re)démarre se déclare appareil actif du compte ; si quelqu'un
  écoutait sur un autre appareil de ce compte à ce moment, l'app bascule sur l'enceinte (en pause).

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
