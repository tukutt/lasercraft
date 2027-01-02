# Ce qui a été testé sur une vraie machine

[English version](real-machine.md)

Essais de ce fork sur une xTool M1 Ultra avec le laser 10 W. **Seul ce que son propriétaire a vu sur la machine compte comme marchant.** Les tests automatiques et le simulateur ne comptent pas. Mis à jour le 2 janvier 2027.

## Bilan

| État | Sens | Essais |
| --- | --- | ---: |
| ✅ Marche | Vu en marche sur la vraie machine | 7 |
| ⚠️ Problème | Essayé sur la vraie machine, avec un problème | 3 |
| ⬜ À essayer | Pas encore essayé, ou pas vu assez clairement pour le dire | 85 |
| ⛔ Pas encore | Ne peut pas encore être essayé | 4 |
| **Total** | | **99** |

## A. Sans la machine

Travailler sur des copies des projets : une ancienne version peut refuser un projet enregistré par une plus récente.

| N° | Quoi faire, et à quoi s'attendre | État | Vu le, ticket |
| --- | --- | --- | --- |
| A1 | Langue : passer en français. Toutes les fenêtres sont en français et les mots sonnent juste. | ⬜ À essayer |  |
| A2 | Onglet **Objet** : changer la position, la largeur, l'angle et le biais d'un rectangle. Annuler revient en arrière à chaque fois. | ⬜ À essayer |  |
| A3 | Texte et images : leurs options sont dans l'onglet **Objet**. Essayer **Seuil**, **Trame** et **Pixels tels quels** sur une photo. | ⬜ À essayer |  |
| A4 | Nommer un calque, enregistrer un défaut pour sa couleur et le retrouver dans un nouveau projet. | ⬜ À essayer |  |
| A5 | Graver puis découper sur un même calque : l'**Aperçu** suit cet ordre. | ⬜ À essayer |  |
| A6 | Appliquer un matériau, changer la puissance, puis **Reprendre du matériau** : la valeur du matériau revient. | ⬜ À essayer |  |
| A7 | Attaches à la main, perforation, bords communs et amorces se voient dans l'**Aperçu**. | ⬜ À essayer |  |
| A8 | Vitesse du laser : 0,5 mm/s est refusé, 1 mm/s est accepté. | ⬜ À essayer |  |
| A9 | Arrondir un coin, tracer un arc, copier en miroir, déformer et masquer une forme, ajouter des lignes de construction et des cotes. | ⬜ À essayer |  |
| A10 | Créer une grille, puis changer l'original : les copies suivent. Copier le long d'un tracé. | ⬜ À essayer |  |
| A11 | Charnière souple, ponts de pochoir, encoches ajustées à une épaisseur, imbrication dans une forme, Data Matrix. | ⬜ À essayer |  |
| A12 | Ouvrir un projet LightBurn. Exporter un PDF, l'imprimer à 100 % et le mesurer : les dimensions sont justes. | ⬜ À essayer |  |
| A13 | Aperçu 3D : aller de la feuille intacte à la pièce finie, écarter les pièces, masquer les chutes. | ⬜ À essayer |  |
| A14 | Passer de l'espace **Dessin** à l'espace **Exécution**. | ⬜ À essayer |  |
| A15 | Ajouter un modèle depuis **Modèles** : la gravure d'abord, les trous ensuite, le contour découpé en dernier. | ⬜ À essayer |  |
| A16 | **Ma machine…** : cocher son matériel. Machine éteinte, **Matériau** propose les réglages de ce laser. | ⬜ À essayer |  |
| A17 | Ouvrir un projet du temps où une feuille avait un seul outil : chaque calque garde son outil et ses réglages. | ⬜ À essayer |  |
| A18 | Ouvrir un projet fait pour une autre machine xTool : une fenêtre nomme cette machine et liste les points à vérifier. | ⬜ À essayer |  |
| A19 | Utiliser l'application dans un navigateur depuis son conteneur, avec Docker. Ne jamais l'ouvrir sur Internet. | ⬜ À essayer |  |
| A20 | Ouvrir une copie d'un projet enregistré avec le tapis électrostatique activé pour toute la feuille : chaque calque avec la lame à pointe fine ou la lame de coupe a **Tapis électrostatique** activé, et l'**Aperçu** est le même. | ⬜ À essayer | [#209](https://github.com/tukutt/lasercraft/issues/209) |
| A21 | Panneau **Objets** : chaque calque a ses objets sous lui. La flèche ne fait que replier la liste. L'œil masque le calque sur le plan de travail, sa ligne le dit, et l'**Aperçu** ne le contient pas. | ⬜ À essayer |  |
| A22 | Machine éteinte : dessiner une forme à marquer, une à découper et une avec une lame, puis ouvrir **Ordre de passage** au-dessus de **Traiter**. Chaque ligne y est, les découpes en dernier, avec les arrêts pour changer d'outil et ce qu'il faut installer, et il est dit que les outils en place ne sont pas connus. | ⬜ À essayer | [#218](https://github.com/tukutt/lasercraft/issues/218) |
| A23 | Machine éteinte : monter une découpe tout en haut avec sa flèche. L'ordre devient manuel et un avertissement dit que la pièce pourrait bouger. **Utiliser l'ordre automatique** remet les découpes en dernier, et annuler ramène chaque ordre. | ⬜ À essayer | [#218](https://github.com/tukutt/lasercraft/issues/218) |
| A24 | Ouvrir une copie d'un ancien projet : **Ordre de passage** affiche **Ordre d'origine**, et l'**Aperçu** est le même qu'avant. | ⬜ À essayer | [#218](https://github.com/tukutt/lasercraft/issues/218) |
| A25 | Ouvrir une copie d'un projet `.xs` qui marque et découpe : dans **Ordre de passage**, tous les marquages sont avant les découpes, sauf si le projet va calque par calque, ce qui est gardé. | ⬜ À essayer | [#219](https://github.com/tukutt/lasercraft/issues/219) |
| A26 | Onglet **Objet**, **Personnaliser l'outil** : désactivé, il montre les réglages du calque. Activé, un changement ne touche que cet objet. Désactivé à nouveau, l'objet reprend les réglages du calque. L'onglet **Calque** change toujours tout le calque. | ⬜ À essayer |  |
| A27 | Machine éteinte : dans l'onglet **Calque**, donner au marquage et à la découpe d'un même calque un niveau d'**Assistance d'air** différent. **Ordre de passage** montre chaque niveau, et une découpe à 0 a un avertissement. | ⬜ À essayer | [#230](https://github.com/tukutt/lasercraft/issues/230) |
| A28 | Machine éteinte : donner à un texte avec une liste de noms la mise en page **Largeur maximale**, puis passer les exemplaires. Seuls les noms trop longs rétrécissent, et le panneau le dit. | ⬜ À essayer | [#231](https://github.com/tukutt/lasercraft/issues/231) |
| A29 | Machine éteinte : dans **Ordre de passage**, ouvrir une ligne qui découpe deux objets et monter le deuxième. **Aperçu** les joue dans le nouvel ordre, et seule cette ligne dit que l'ordre est le vôtre. | ⬜ À essayer | [#237](https://github.com/tukutt/lasercraft/issues/237) |
| A30 | Machine éteinte : sélectionner un objet. Aucune barre ne s'ouvre au-dessus du dessin, qui ne bouge pas. L'onglet **Objet** commence par l'ordre, l'alignement, la symétrie et le décalage ; avec plusieurs objets, l'alignement est en premier. Modifier un texte et les nœuds d'un tracé depuis cet onglet. | ⬜ À essayer |  |
| A31 | Machine éteinte : **+ Nouveau** sans rien de sélectionné, choisir l'outil et les réglages du calque, puis dessiner. L'objet va sur ce calque, et le calque reste quand on supprime l'objet. | ⬜ À essayer | [#239](https://github.com/tukutt/lasercraft/issues/239) |
| A32 | Machine éteinte : à droite, une seule rangée d'onglets, **Objet**, **Calque**, **Machine** et **Ordre**, qu'on ne peut pas fermer. Sélectionner un objet affiche **Objet**, cliquer un calque affiche **Calque**. Glisser un onglet ailleurs, ou l'ouvrir dans une fenêtre, puis le ramener. | ⬜ À essayer |  |
| A33 | Machine éteinte, bibliothèque de matériaux : un matériau **Clothes**, un **UV Crystal Label** et un métal miroir peuvent être choisis, et leurs avertissements sont écrits en clair. | ⬜ À essayer | [#214](https://github.com/tukutt/lasercraft/issues/214) |

## B. Connexion et déplacements

Fermer tout autre programme connecté à la machine. Rester à côté et ne pas y mettre les mains pendant qu'elle bouge.

| N° | Quoi faire, et à quoi s'attendre | État | Vu le, ticket |
| --- | --- | --- | --- |
| B1 | Se connecter avec le laser 10 W. | ✅ Marche | au 1er janvier 2027 |
| B2 | Retour à l'origine avec le laser 10 W. | ✅ Marche | au 1er janvier 2027 |
| B3 | **Encadrement** avec le laser 10 W. | ✅ Marche | au 1er janvier 2027 |
| B4 | Arrêter un encadrement depuis l'application : la tête s'arrête. | ⬜ À essayer |  |
| B5 | Lire les réglages de la machine, déplacer la tête avec les flèches et mesurer la **Distance**. | ⬜ À essayer |  |
| B6 | Choisir **Traiter** juste après la mesure de la distance : pas de refus parce que la machine est occupée. Ne pas démarrer le travail. | ⬜ À essayer |  |
| B7 | **Marquer une zone** avec le viseur : la feuille de l'aperçu 3D prend cette taille. | ⬜ À essayer |  |
| B8 | **Sur la machine** liste le module, la pompe à air et le tapis électrostatique, et suit quand on en débranche un. | ⬜ À essayer |  |
| B9 | Sans module : l'application se connecte, dit **Aucun module détecté** et refuse tout mouvement. | ⬜ À essayer |  |
| B10 | **Déplacer la tête** dans l'onglet **Machine** : vider le plateau, choisir 1 mm, puis appuyer une fois sur chaque flèche. La tête va dans le sens de la flèche, et le bouton du milieu la ramène à l'origine. Dans l'espace **Exécution**, les mêmes flèches sont dans le panneau **Exécution**. | ⬜ À essayer | [#223](https://github.com/tukutt/lasercraft/issues/223) |
| B11 | Fenêtre des appareils, **Bibliothèque d'appareils**, machine éteinte puis allumée : elle y est les deux fois, pas trouvée puis trouvée sur le réseau, et **Connecter** fonctionne depuis là. | ⬜ À essayer | [#240](https://github.com/tukutt/lasercraft/issues/240) |
| B12 | Plateau vide, **Marquer une zone**, rectangle, marquer un point, puis **Pause pour déplacer la tête**. La machine quitte son mode de marquage, les flèches à 1 mm et le retour à l'origine déplacent la tête comme d'habitude, et **Reprendre le marquage** relance le marquage avec le premier point. Marquer le second point : la zone a ses deux points, au bon endroit. | ⬜ À essayer | [#259](https://github.com/tukutt/lasercraft/issues/259) |

## C. Sécurité

À faire avant tout autre travail au laser, sur une chute connue, avec des réglages faibles et un travail de quelques minutes. Savoir où est l'arrêt de la machine. **Si la pause ou l'annulation échoue, ne pas aller plus loin.**

| N° | Quoi faire, et à quoi s'attendre | État | Vu le, ticket |
| --- | --- | --- | --- |
| C1 | Marquer le contour d'un petit carré : il ne démarre qu'avec le bouton de la machine, et se termine. | ⬜ À essayer |  |
| C2 | Lancer un deuxième travail juste après la fin du premier. | ⬜ À essayer |  |
| C3 | Pause, continuer, puis annuler depuis l'application : la machine s'arrête vraiment. | ⬜ À essayer |  |
| C4 | Couper le réseau de l'ordinateur pendant un travail : l'application dit que le laser est peut-être encore en marche. L'arrêter ou le laisser finir avec les boutons de la machine. | ⬜ À essayer |  |
| C5 | **Reconnecter** ensuite : un nouveau travail est accepté quand la machine se dit au repos. | ⬜ À essayer |  |
| C6 | Envoyer un travail au laser avec le tapis électrostatique dans la machine : il est refusé avant tout envoi. Ne pas appuyer sur le bouton de la machine. | ⬜ À essayer |  |

## D. Laser

Après la partie C, sur des chutes. Rester près de la machine, extraction en marche.

| N° | Quoi faire, et à quoi s'attendre | État | Vu le, ticket |
| --- | --- | --- | --- |
| D1 | Graver puis découper sur un même calque : bon ordre, bien aligné. | ⬜ À essayer |  |
| D2 | **Échelle de puissance** : trois carrés à 50, 100 et 150 % sont différents. | ⬜ À essayer |  |
| D3 | Grille d'essai avec **Lignes par cm**, puis enregistrer le meilleur carré comme matériau. | ⬜ À essayer |  |
| D4 | Essais de détails fins et de modes d'image. Pas sur du papier : leurs étiquettes sont à 50 % et 150 mm/s. | ⬜ À essayer |  |
| D5 | Une photo en **Trame** et un logo en **Seuil**. | ⬜ À essayer |  |
| D6 | Les attaches placées à la main tiennent la pièce. | ⬜ À essayer |  |
| D7 | Perforer du carton, puis le plier le long de la ligne. | ⬜ À essayer |  |
| D8 | Amorces : la marque de départ est dans la chute. L'encadrement ne les compte pas, laisser de la marge. | ⬜ À essayer |  |
| D9 | Petits carrés collés avec bords communs : chacun se détache. Pas avec le décalage de coupe. | ⬜ À essayer |  |
| D10 | **Essai du trait de coupe**, puis un carré de 20 mm mesuré au pied à coulisse. | ⬜ À essayer |  |
| D11 | Une petite boîte ajustée à l'épaisseur réelle s'assemble. | ⬜ À essayer |  |
| D12 | Une charnière souple, sur un calque à part avant le contour, se plie. | ⬜ À essayer |  |
| D13 | Remplir une vraie chute avec l'imbrication. Couper la **Sortie** du contour de la chute, sinon il est brûlé. | ⬜ À essayer |  |
| D14 | Imprimer sur papier, puis découper sur deux repères : mesurer l'écart en X et en Y. | ⬜ À essayer |  |
| D15 | Ouvrir un projet .lac avec la machine connectée, et lancer d'abord sa plus petite feuille sur une chute. | ⬜ À essayer |  |
| D16 | Ouvrir un projet .xs avec des attaches placées à la main, dont un objet agrandi, tourné ou retourné : l'**Aperçu** montre chaque attache à la même place que dans l'original, et les attaches tiennent la pièce pendant la découpe. | ⬜ À essayer | [#222](https://github.com/tukutt/lasercraft/issues/222) |
| D17 | Ouvrir un projet .xs avec des images corrigées (luminosité, flou, points, croquis, relief). Comparer l'**Aperçu** à l'original, puis graver les plus petites sur une chute : elles ressemblent à l'original. | ⬜ À essayer | [#222](https://github.com/tukutt/lasercraft/issues/222) |
| D18 | Graver deux fois la même petite image aux traits fins : **Mode gravure** sur **Bidirectionnel**, puis sur **Unidirectionnel**, dans les options de l'image. La deuxième grave chaque ligne de gauche à droite, laser éteint au retour, et prend plus de temps. Comparer les bords. | ⬜ À essayer |  |
| D19 | Graver une petite photo avec **Angle de balayage** à 45°, dans les options de l'image, puis une autre en deux passes à faible puissance avec **Rotation à chaque passe** à 90°. Les lignes montent de gauche à droite, puis se croisent. L'image n'est pas tournée et les deux passes tombent l'une sur l'autre. | ⬜ À essayer |  |

## E. Lames et stylo

Après la partie C. Rester près de la machine, utiliser des chutes, partir de la pression la plus basse et s'arrêter à la première surprise. Si un cadre est décalé d'environ 3 cm, ne rien couper et le signaler.

| N° | Quoi faire, et à quoi s'attendre | État | Vu le, ticket |
| --- | --- | --- | --- |
| E1 | Lame de coupe dans le module multifonction : elle est nommée après la connexion. | ✅ Marche | 1er janvier 2027 |
| E2 | **Encadrement** avec la lame de coupe, plateau vide : le cadre est au bon endroit et la lame reste levée. | ✅ Marche | 1er janvier 2027 |
| E3 | Premier trait avec la lame de coupe, sur papier : un rectangle de 51 × 25 mm à 45 g, 10 mm/s, un passage. Il laisse une trace visible sans couper, comme prévu à la pression la plus basse. | ✅ Marche | 1er janvier 2027 |
| E4 | Couper vraiment avec la lame de coupe : monter par étapes (80, 120, 160 g), noter la pression qui coupe et regarder les coins. | ⬜ À essayer |  |
| E5 | Lame rotative : nommée après la connexion. Elle n'a pas été reconnue en deux connexions. Une correction est en place, pas encore essayée sur la machine. | ⚠️ Problème | 1er janvier 2027, [#206](https://github.com/tukutt/lasercraft/issues/206) |
| E6 | **Relire la lame** nomme la lame sans se reconnecter. La machine bouge environ 4 secondes : ne pas y mettre les mains. | ⬜ À essayer |  |
| E7 | Lame rotative : **Encadrement** plateau vide, la lame reste levée. | ⬜ À essayer |  |
| E8 | Couper du tissu ou du feutre avec la lame rotative, **sans le tapis électrostatique** : 45 g d'abord, puis 200, 500 et 1000 g. Ne pas commencer par les réglages de la bibliothèque, de 1500 à 1900 g. | ⬜ À essayer |  |
| E9 | Lame à pointe fine, papier sur un tapis de coupe, pression faible : un carré de 20 mm avec un trou. Le trou est coupé d'abord, les coins sont nets, la pièce se détache. | ⬜ À essayer |  |
| E10 | Le même essai sur le tapis électrostatique, option activée : le papier est coupé, pas le tapis. | ⬜ À essayer |  |
| E11 | Papier, cuir ou tissu choisi dans **Matériau** : le travail se prépare et **Démarrer** est disponible. Le papier a été refusé avant le traitement. Une correction est en place, pas encore essayée sur la machine. | ⚠️ Problème | 1er janvier 2027, [#207](https://github.com/tukutt/lasercraft/issues/207) |
| E12 | Un travail au laser avec le module multifonction monté est refusé, et la machine ne bouge pas. | ⬜ À essayer |  |
| E13 | Stylo de dessin : contours et formes remplies. | ⬜ À essayer |  |
| E14 | **Tapis électrostatique** dans l'onglet **Calque**, activé pour un calque avec une lame et pas pour un autre : chaque calque garde son réglage, et l'onglet dit si le tapis est détecté quand on le branche et le débranche. | ⬜ À essayer | [#209](https://github.com/tukutt/lasercraft/issues/209) |

## F. Plusieurs outils dans un travail

Le laser peut brûler un tapis de coupe, et certains tapis dégagent des fumées nocives. En utiliser un que son fabricant autorise sous un laser, garder l'extraction en marche et rester près de la machine.

| N° | Quoi faire, et à quoi s'attendre | État | Vu le, ticket |
| --- | --- | --- | --- |
| F1 | Laser et lame à pointe fine dans un même dessin : encadrer d'abord, puis un trait laser très faible et une coupe légère. Mesurer l'écart ; au-delà de 0,3 mm, s'arrêter et le signaler. | ⬜ À essayer |  |
| F2 | Changement d'outil : la machine s'arrête, l'application demande l'outil suivant et refuse un mauvais outil ou un module mal verrouillé. | ⬜ À essayer |  |
| F3 | Changement de tapis entre deux calques : la machine s'arrête, l'application demande de mettre ou de retirer le tapis, et ne continue pas tant que le tapis ne correspond pas. Remettre le matériau exactement à la même place, puis mesurer l'écart entre les deux calques. Un calque au laser qui suit redemande la **Distance**. | ⬜ À essayer | [#209](https://github.com/tukutt/lasercraft/issues/209) |
| F4 | Deux calques marqués puis découpés, et un troisième pour une lame, sur une chute à faible puissance : la machine marque les deux, découpe les deux, puis s'arrête pour la lame, comme l'**Ordre de passage** l'a montré. | ⬜ À essayer | [#218](https://github.com/tukutt/lasercraft/issues/218) |
| F5 | Sur une chute de bois, avec le premier modèle de pompe : un calque qui marque avec l'air à 0 et découpe à 4. L'air est coupé pendant le marquage et fort pendant la découpe. | ⬜ À essayer | [#230](https://github.com/tukutt/lasercraft/issues/230) |
| F6 | Sur une chute, deux formes séparées dans une même ligne, déplacées à la main dans **Ordre de passage** : la machine les découpe dans l'ordre affiché. | ⬜ À essayer | [#237](https://github.com/tukutt/lasercraft/issues/237) |
| F7 | Sur une chute, une pièce découpée sur un calque et ses trous sur un autre, avec l'ordre laissé en automatique : la machine découpe d'abord les trous, puis la pièce. Pareil avec une lame, trous et pièce sur un même calque. | ⬜ À essayer | [#252](https://github.com/tukutt/lasercraft/issues/252) |

## G. Impression en couleur

Retirer le capuchon magnétique de la tête avant un test ou une impression, et le remettre ensuite. Rester près de la machine.

| N° | Quoi faire, et à quoi s'attendre | État | Vu le, ticket |
| --- | --- | --- | --- |
| G1 | Se connecter avec le module jet d'encre. | ✅ Marche | 29 décembre 2026 |
| G2 | **Test d'encre** : trois couleurs sur le papier d'essai. Il va jusqu'au bout mais aucune encre ne sort, ce qui oriente vers la cartouche. | ⚠️ Problème | 1er janvier 2027, [#162](https://github.com/tukutt/lasercraft/issues/162) |
| G3 | Retour à l'origine avec le module jet d'encre. Vider le plateau d'abord et être prêt à couper le courant. | ⬜ À essayer |  |
| G4 | Imprimer une petite charte de couleurs : comparer les couleurs et la taille. | ⬜ À essayer |  |
| G5 | Imprimer, puis découper autour de l'image : mesurer l'écart. | ⬜ À essayer |  |

## H. Ne peut pas encore être essayé

| N° | Quoi faire, et à quoi s'attendre | État | Vu le, ticket |
| --- | --- | --- | --- |
| H1 | Embout de transfert de feuille : pas encore fait. | ⛔ Pas encore |  |
| H2 | Accessoire rotatif pour les objets ronds : pas encore fait. | ⛔ Pas encore | [#44](https://github.com/tukutt/lasercraft/issues/44) |
| H3 | Placement d'une feuille imprimée à partir d'une photo : pas encore fait. | ⛔ Pas encore | [#46](https://github.com/tukutt/lasercraft/issues/46) |
| H4 | Stylo de dorure à chaud : fait, mais le propriétaire de la machine d'essai n'en a pas. Les résultats d'autres propriétaires sont bienvenus. | ⛔ Pas encore |  |

## Signaler un résultat

Vous avez une M1 Ultra ? [Ouvrez un ticket](https://github.com/tukutt/lasercraft/issues/new) avec le numéro de l'essai et :

- la machine et le module monté (10 W, 20 W, multifonction avec sa lame, jet d'encre) ;
- la version de Lasercraft, ou le commit utilisé ;
- ce que vous attendiez et ce qui s'est passé, avec le message exact s'il y en a un.

N'indiquez ni numéro de série, ni adresse réseau, ni dessin qui n'est pas à vous. Commencez sur une chute, restez près de la machine et arrêtez-vous à la première surprise.
