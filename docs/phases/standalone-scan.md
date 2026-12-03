# Zelfstandig zoeken en handmatig beoordelen

De scanner en webapp delen dezelfde database en configuratie. De systemd-timer en «nu zoeken» starten dezelfde scanner; die stuurt vondsten zelf via de gedeelde Discord-configuratie. Een beoordelingsverzoek zet alleen een rij in de bestaande wachtrij. De CLI leest en verwerkt die rij. [Gebruikersacties](../product-map/README.md) · [Afspraken voor de app](../app-afspraken.md).

- [x] Een onbekende advertentie wordt geweigerd. Dubbel klikken levert één verzoek op en stuurt geen Discord-bericht.
- [x] Een antwoord via de CLI verschijnt na herladen in de kaart. Een afgerond verzoek verdwijnt uit de wachtrijmelding.
- [x] De scanner meldt topvondsten luid en ingestelde goede deals stil. De app stuurt scanneruitvoer niet zelf door naar Discord.
- [x] De timer past het venster in Europe/Amsterdam toe, ook bij zomer- en wintertijd. De scanner voorkomt een gelijktijdige ronde.
- [x] Een proefvoorstel kan eerst alleen worden gecontroleerd. De CLI paste daarna een geldig voorstel toe en liet een te grote prijswijziging en de handmatige tabel ongemoeid.

Gebruik voor een verhuizing altijd een verse consistente kopie en activeer de timer pas nadat oude schrijvers en de vorige scanplanning uit staan. De nieuwe units worden niet door `deploy.sh` geactiveerd.
