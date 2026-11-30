# MicGarde — performances, comparatif et sécurité

Mesures réalisées le 30/11/2026 sur le PC de développement : Ryzen 7 7800X3D, RTX 5080,
32 Go de RAM, Windows 10 LTSC 21H2, micro USB 48 kHz mono. Pourcentages CPU exprimés
« du PC » (tous cœurs) sauf mention « d'un cœur ».

## En bref

| | MicMute (avant) | NVIDIA Broadcast | MicGarde · DeepFilterNet | MicGarde · NVIDIA RTX |
|---|---|---|---|---|
| Coupure micro + raccourci | oui | non | oui (F2, push-to-talk F3) | oui |
| Réduction de bruit | non | oui (IA, GPU) | oui (IA, processeur) | oui (IA, GPU, même technologie que Broadcast) |
| Carte graphique requise | — | RTX | aucune | RTX 20 à 50 |
| Mémoire vive | ~1 Mo | **~1,2 Go** | **~21 Mo** (appli) + ~10 Mo (module) | ~370 Mo en usage, **39 Mo** au repos (1) |
| Processeur | négligeable | ~0,7 % | 0,13 % (appli) + 2 à 3 % **d'un cœur** pendant l'usage du micro | 0,2 % (appli) |
| Carte graphique | — | **~14 % en continu** | 0 % | ~1 à 1,5 % · 266 Mo de mémoire vidéo |
| Périphérique virtuel | — | oui (« Microphone (NVIDIA Broadcast) ») | non : le micro réel est traité | non |
| Latence ajoutée | — | non mesurée | ~10 ms + délai du modèle | ~30 ms + délai du modèle |
| Fichier | 117 Ko, non signé, signalé par Defender | ~1 Go installé | un exe de 34 Mo | + paquet NVIDIA « Audio Effects » (gratuit) |

(1) Le moteur NVIDIA est libéré après 60 s sans aucune appli qui utilise le micro et se
recharge en 0,3 s ; DeepFilterNet assure la transition.

## Comment ça marche

```
Micro ──► moteur audio Windows (audiodg) ──► toutes les applis (Discord, OBS, jeux…)
             │  module MicGarde (APO)
             │   ├─ DeepFilterNet3 sur le processeur (par défaut, tous les PC)
             │   └─ ou envoi des blocs de 10 ms à l'appli ─► moteur NVIDIA sur la carte RTX
             ▼                                  ▲
        mémoire partagée (réglages, vumètres, blocs audio)
             ▲
        Appli MicGarde (fenêtre, icône, raccourcis, badge)
```

- **Le module (APO)** est le mécanisme officiel de Windows pour les effets audio des
  pilotes. Il est chargé par `audiodg.exe` sur le micro choisi : aucun pilote noyau, aucune
  signature de pilote, aucun câble virtuel.
- **DeepFilterNet3** tourne dans le module lui-même : il fonctionne même appli fermée.
- **Le moteur NVIDIA** tourne dans l'appli, pas dans le service audio (les bibliothèques
  NVIDIA pèsent ~1 Go : les charger dans `audiodg` serait risqué pour tout le son du PC).
  Le module lui envoie chaque bloc de 10 ms et récupère le résultat 20 ms plus tard ; si un
  bloc n'est pas prêt, le son brut est utilisé pour ce bloc (aucun trou). Si l'appli est
  fermée ou le moteur en erreur, le module repasse seul sur DeepFilterNet en 300 ms.

## Détail des mesures

### Appli seule (fenêtre fermée)
| Moteur | CPU | RAM (ensemble de travail / privée) | GPU |
|---|---|---|---|
| DeepFilterNet | 0,13 % | 21 Mo / 6 Mo | 0 % |
| NVIDIA RTX | 0,13 à 0,22 % | 370 Mo / 676 Mo (bibliothèques NVIDIA) | 1 à 1,5 % · 266 Mo VRAM |

Fenêtre ouverte : +0,6 à 0,8 % CPU (vumètres à 30 images/s), arrêtés dès qu'elle est fermée.

### Moteurs de réduction de bruit
| | DeepFilterNet3 (processeur) | NVIDIA Audio Effects (RTX 5080) |
|---|---|---|
| Calcul par bloc de 10 ms | ~0,2 à 0,3 ms (2 à 3 % d'un cœur) | 0,1 ms en moyenne, 0,8 ms au pire |
| Chargement | 150 ms | 0,3 s (16 s une seule fois au tout premier lancement) |
| Bruit pur (sans voix), intensité max | supprimé | supprimé (−94 dB) |
| Canal module ↔ appli | — | 598/598 blocs rendus, 0 en retard |

Mémoire du moteur NVIDIA : 360 Mo chargé → 39 Mo après libération (mesuré).

## Choisir son moteur et son intensité

- **DeepFilterNet** (tous les PC) : intensité conseillée **20 à 30 dB** (défaut 24 dB).
  « Max » (sans limite) supprime le plus de bruit mais abîme la voix (voix « sous l'eau »).
- **NVIDIA RTX** (carte RTX) : qualité NVIDIA Broadcast. Intensité conseillée **100 %**
  (défaut). Nécessite le paquet gratuit « Audio Effects » pour la série de la carte, sur la
  [page NVIDIA](https://www.nvidia.com/en-us/geforce/broadcasting/broadcast-sdk/resources/).
- Chaque moteur garde sa propre intensité.

Modèles processeur étudiés (novembre 2026) : OpenNC est légèrement en dessous de
DeepFilterNet3 sur de vrais enregistrements ; DPDFNet n'a pas de comparaison publiée face à
DeepFilterNet3. DeepFilterNet3 reste le meilleur choix documenté sur processeur.

## Sécurité

### Points vérifiés et corrigés
| Risque | Correction |
|---|---|
| Le module écrivait un journal dans `C:\ProgramData\MicGarde`, dossier ouvert en écriture au service audio : un lien symbolique placé là aurait pu détourner une écriture faite avec le compte du service | Le module n'écrit plus aucun fichier (canal de débogage Windows uniquement) ; le dossier et ses droits sont supprimés à l'installation |
| Mémoire partagée lisible par les processus en intégrité basse (onglets de navigateur isolés) : accès possible au son du micro | Étiquette d'intégrité moyenne avec interdiction de lecture et d'écriture pour les niveaux inférieurs |
| Valeurs de réglage et son rendu par l'appli lus par `audiodg` sans contrôle | Intensité bornée (0–100 dB, 0–100 %), valeurs invalides remplacées ; son rendu borné à [−1, 1], NaN/infinis remplacés par du silence |
| Identifiant de micro utilisé pour construire un chemin de registre écrit en administrateur | Validation stricte : uniquement un GUID `{8-4-4-4-12}` |
| `powershell` résolu via le PATH dans la commande administrateur | Chemin système complet |
| Le moteur NVIDIA est chargé dans l'appli, jamais dans le service audio | (conception) une erreur NVIDIA ne peut pas couper le son de Windows |
| Chaque point d'entrée du module est protégé contre les paniques | (conception) une erreur du module ne fait pas tomber `audiodg` |

### Risques résiduels (connus)
- **PC partagé entre plusieurs sessions ouvertes en même temps** : la mémoire partagée est
  accessible aux utilisateurs connectés interactivement ; un autre utilisateur connecté en même
  temps pourrait lire le son du micro qui passe par le module. Sans conséquence sur un PC
  personnel.
- **Exécutable non signé** : SmartScreen peut l'avertir au premier lancement. Pour la
  commande administrateur (installation du module), placer `MicGarde.exe` dans un dossier
  protégé (ex. `C:\Program Files\MicGarde`) évite qu'un autre programme du même utilisateur
  puisse le remplacer ou déposer une DLL à côté.
- **Paquet NVIDIA** : chargé depuis le dossier indiqué par `NVAFX_SDK_DIR` (posé par
  l'installeur NVIDIA). La signature de la DLL n'est pas encore vérifiée avant chargement.

## Bugs corrigés lors de la revue
- Intensité incohérente en changeant de moteur : un même cran valait 30 dB pour
  DeepFilterNet et 46 % pour NVIDIA. Chaque moteur a maintenant sa propre intensité.
- Retour de NVIDIA vers DeepFilterNet : le modèle reprenait avec un état interne périmé ;
  il est réinitialisé à chaque changement.
- Changer de moteur pendant le chargement de NVIDIA figeait la fenêtre (jusqu'à plusieurs
  secondes) ; l'arrêt ne bloque plus l'interface.
- Micro débranché : message d'erreur répété chaque seconde dans le journal ; un seul message
  par changement d'état désormais.
- Curseur d'intensité : la partie claire partait du milieu au lieu de la gauche.

## Diagnostic
```
MicGarde.exe status        état du module en direct (moteur actif, blocs, retards, niveaux)
MicGarde.exe nvidia-test   charge le moteur NVIDIA et mesure son temps de calcul
MicGarde.exe engine-test   teste le canal module ↔ appli (gain de test, 8 s)
MicGarde.exe set on|off|<dB>
```
