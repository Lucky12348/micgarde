# MicGarde

**Coupure du micro + réduction de bruit IA intégrée au micro, pour Windows.**
Un seul exécutable, sans câble virtuel, sans carte graphique, sans abonnement.

[![Made with Slint](https://raw.githubusercontent.com/slint-ui/slint/master/logo/MadeWithSlint-logo-whitebg.png)](https://slint.dev)

## Ce que fait MicGarde

- **Couper / réactiver le micro** avec un raccourci (F2 par défaut) ou en cliquant sur la carte d'état.
  Les raccourcis ne « volent » pas la touche : F2 continue de renommer un fichier dans l'Explorateur.
- **Push-to-talk** (F3 par défaut) : le micro est ouvert tant que la touche est maintenue.
- **Réduction de bruit** directement *dans* le micro : Discord, OBS, jeux, navigateur… toutes
  les applis reçoivent la voix débruitée, sans réglage de leur côté. Deux moteurs au choix
  (Réglages › Moteur de réduction de bruit) :
  - **DeepFilterNet3** : sur le processeur, fonctionne sur tous les PC (moteur par défaut) ;
  - **NVIDIA RTX** : la technologie de NVIDIA Broadcast, sur une carte RTX 20 à 50. Nécessite
    le paquet gratuit « Audio Effects » de NVIDIA ([page de téléchargement](https://www.nvidia.com/en-us/geforce/broadcasting/broadcast-sdk/resources/)),
    installé par l'utilisateur (sa licence n'autorise pas à l'intégrer). Si MicGarde est fermé
    ou que la carte n'est pas disponible, le module repasse automatiquement sur DeepFilterNet.
- **Badge à l'écran** (étiquette, icône seule, barre ou cadre ; 6 positions ; option badge vert
  « EN DIRECT »), bips de changement d'état, lancement avec Windows.

Mesures détaillées, comparatif et revue de sécurité : [docs/PERFORMANCES-ET-SECURITE.md](docs/PERFORMANCES-ET-SECURITE.md).

| | NVIDIA Broadcast | MicGarde |
|---|---|---|
| Matériel | Carte RTX | N'importe quel processeur x64 |
| Mémoire | ~1,2 Go | ~25 Mo (appli) + ~10 Mo (module audio) |
| Calcul | GPU en continu | ~2 % d'un cœur |
| Périphérique virtuel | Oui | Non : le micro réel est traité |

## Comment ça marche

```
Micro ──► [moteur audio Windows : module MicGarde (APO) + DeepFilterNet3] ──► toutes les applis
                                   ▲ mémoire partagée (on/off, intensité, vumètres)
                              Appli MicGarde
```

La réduction de bruit est un **APO** (Audio Processing Object), le mécanisme officiel de
Windows pour les effets audio des pilotes. Il est chargé par `audiodg.exe` sur le micro choisi,
traite des blocs de 10 ms (48 kHz) et ajoute environ 10 ms de latence. Il ne nécessite aucun
pilote noyau ni signature : l'installation (droits administrateur, une fois) l'enregistre
dans le registre et redémarre le service audio.

Le module fonctionne même quand l'appli est fermée (réglages par défaut : actif, intensité
maximale) ; l'appli sert à le piloter et à couper le micro.

## Installation

Télécharger `MicGarde-Setup-<version>.exe` dans les
[Releases](https://github.com/Lucky12348/micgarde/releases) et le lancer : installation dans
`C:\Program Files\MicGarde`, raccourci dans le menu Démarrer, désinstallation depuis
*Paramètres › Applications* (retire aussi le module audio). Les empreintes SHA-256 sont dans
`SHA256SUMS.txt`. L'exécutable n'est pas signé : Windows SmartScreen peut demander une
confirmation (« Informations complémentaires › Exécuter quand même »).

## Utilisation

1. Lancer MicGarde (menu Démarrer).
2. Module **03 · MODULE AUDIO WINDOWS** → **INSTALLER** (fenêtre UAC ; le son se coupe ~2 s).
3. Régler l'intensité avec le potentiomètre (glisser verticalement ou molette).

Pour tout retirer : **RETIRER** dans le module 03, décocher « Lancer avec Windows », supprimer l'exe.

Limites connues :
- micro réglé sur une autre fréquence que 48 kHz : le son passe sans traitement ;
- si les « améliorations audio » sont désactivées pour le micro dans Windows, le module n'est pas chargé ;
- une appli qui ouvre le micro en mode exclusif ou « brut » (RAW) contourne les effets Windows.

## Compiler

Prérequis : [Rust](https://rustup.rs) (toolchain `x86_64-pc-windows-gnu`) et MinGW-w64
([WinLibs](https://winlibs.com), variante MSVCRT).

```powershell
.\build.ps1        # → dist\MicGarde.exe, et dist\MicGarde-Setup-<version>.exe si Inno Setup 6 est installé
```

Publier une version : mettre le numéro dans `Cargo.toml` (`[workspace.package] version`), puis
pousser l'étiquette correspondante (`git tag v0.1.0` puis `git push origin v0.1.0`). La
compilation GitHub Actions (`.github/workflows/release.yml`) crée un brouillon de version avec
l'installateur, l'exe et les empreintes ; il reste à le relire et le publier.

Diagnostic : `MicGarde.exe status` (état du module en direct), `MicGarde.exe set on|off|<dB>`.

## Organisation du code

| Dossier | Contenu |
|---|---|
| `crates/apo` | Module audio (DLL COM chargée par audiodg) : objet COM agrégeable écrit à la main, négociation de format, DeepFilterNet3 |
| `crates/app` | Application : interface Slint, icône, raccourcis, coupure du micro, installation de l'APO |
| `crates/shared` | Identifiants et bloc de contrôle partagés entre les deux |

## Licence

MIT, voir [LICENSE](LICENSE). Composants tiers : [THIRD_PARTY.md](THIRD_PARTY.md).
